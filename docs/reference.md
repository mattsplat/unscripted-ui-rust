# Reference

Every template attribute, macro and public function in `unscripted-ui`, in tables. The pages
linked in the last column explain each one.

## Template attributes

### Attributes you write

| Attribute | Does | More |
|---|---|---|
| `u-on:<event>="action"` | Calls the action on that event: `click`, `dblclick`, `submit`, `input`, `change`, `keydown`, `keyup`, `focus`, `blur`. Each `u-on` from the target up to the component's root runs | [Actions](actions.md) |
| `u-on:click="remove(3)"` | With arguments, as JSON. Strings may be in single quotes and object keys bare: `pick('red', {size: 2})` | [Actions](actions.md) |
| `.prevent`, `.stop` | Calls `preventDefault()`; stops the event going further up | [Actions](actions.md) |
| `.self` | Only when the event's target is this element | [Actions](actions.md) |
| `.once` | Only the first time | [Actions](actions.md) |
| `.window` | Listens on `window`, which also allows `u-on:resize.window` and `u-on:scroll.window` | [Actions](actions.md) |
| `.outside` | `u-on:click.outside`: a click anywhere but in this (visible) element | [Actions](actions.md) |
| `.enter`, `.escape`, `.space`, `.tab`, `.up`, `.down`, `.left`, `.right`, `.delete`, `.backspace`, or one character | Key events: only for that key | [Actions](actions.md) |
| `.ctrl`, `.shift`, `.alt`, `.meta` | Only with that key held | [Actions](actions.md) |
| `u-confirm="Sure?"` | With a `u-on` on the same element: asks first, and does nothing if cancelled | [Actions](actions.md) |
| `u-model="field"` | Binds an input, textarea or select to a field, or a path such as `form.title` or `items.0.done`. Sets it as you type, then runs the `updated` hook | [Forms](forms.md) |
| `u-model.lazy`, `u-model.blur` | Sets it when the field is left, rather than on each keystroke | [Forms](forms.md) |
| `u-model.number`, `u-model.boolean` | Sets a number (`null` when empty), or a bool (`"true"` or `"1"`) | [Forms](forms.md) |
| `u-model` on a checkbox, radio or select | A checkbox sets a bool, or adds and removes its `value` in a list field. A radio sets its `value`. A `multiple` select sets a list | [Forms](forms.md) |
| `u-model` on `<input type="file">` | Uploads the chosen files at once; the field gets an `Upload`, or a list with `multiple` | [File uploads](file-uploads.md) |
| `u-loading="save"` | Shown only while that action runs; `save,remove` for either, no value for any. For an upload or the `updated` hook, name the field | [Loading states](loading-states.md) |
| `u-loading.remove` | Hidden while it runs, instead | [Loading states](loading-states.md) |
| `u-loading.delay` | Shown only once it has run for 200 ms | [Loading states](loading-states.md) |
| `u-offline` | Shown only while the page can't reach the server | [Offline](offline.md) |
| `u-online` | Hidden while the page can't reach the server | [Offline](offline.md) |
| `u-stream="name"` | Where `stream("name", text)` appends text during a server call | [Streaming](streaming.md) |
| `u-poll="action"`, `u-poll.5s`, `u-poll.500ms` | Calls the action on a timer, every 2 s unless given, while the tab is shown. No value: re-renders | [Polling](polling.md) |
| `u-init="action"` | Calls the action once, when the element first appears. No value: re-renders | [Polling](polling.md) |
| `u-key="{{ item.id }}"` | Which item an element is, so a render keeps it as a list changes. `id` works too | [How it works](how-it-works.md#rendering-and-morphing) |
| `u-ignore` | Renders leave the element alone, with its attributes and children | [Events](events.md) |
| `u-transition` | Fades the element in when it's added and out when it's removed (the `u-enter-from` and `u-leave-to` classes) | [How it works](how-it-works.md#rendering-and-morphing) |
| `u-navigate` | On an `<a>`: goes to the page without reloading the wasm | [Navigation](navigation.md) |
| `u-persist="name"` | Kept as it is across `u-navigate` page changes, in place of the next page's element with the same name | [Navigation](navigation.md#keeping-an-element) |

### Actions the page knows

Used anywhere an action's name goes, such as `u-on:click="$refresh"`.

| Action | Does | More |
|---|---|---|
| `$refresh` | Renders the component again | [Actions](actions.md) |
| `$set('field', value)` | Sets a field, as `u-model` does, then runs `updated` | [Actions](actions.md) |
| `$parent.action(...)` | Calls an action of the component that holds this one | [Nested components](nested-components.md) |
| `$dispatch('name', payload)` | Dispatches an event to the page's components | [Events](events.md) |
| `$dispatchTo('component', 'name', payload)` | Dispatches it to components of that name only | [Events](events.md) |

### Template helpers

| Helper | Where | Does | More |
|---|---|---|---|
| `error("field")` | Component templates | The field's first validation message from the last failed action, or nothing. Takes paths, such as `error("form.title")` | [Forms](forms.md) |
| `errors` | Component templates | All of them: a map from field to messages. A component can't have a field called `error` or `errors` | [Forms](forms.md) |
| `component("name", props, key=..., lazy=true, placeholder="...")` | Component templates and page views | A child component from its `Default`, with the props (a map) over it. `key` matches it across renders; `lazy` mounts it on the server once it's on screen, showing `placeholder` meanwhile (text, or HTML marked `\|safe`) | [Nested components](nested-components.md) |
| `unscripted_scripts("/app.wasm")` | The layout | `ui.js`, your wasm, and the runtime that starts it, with the transport and poll interval | [Installation](installation.md) |
| `\|safe` | Anywhere | MiniJinja's filter: outputs a value without escaping it. Everything else is escaped | [Security](security.md#escaping-and-safe) |

The rest of MiniJinja's syntax works as usual: `{% if %}`, `{% for %}` with `{% else %}`,
filters such as `|length` and `|tojson`, `{% break %}` and `{% continue %}`, and `{% include %}`,
`{% extends %}` and `{% import %}` with other components' templates by name, the same in the
browser as on the server. In your Laravel views, `{% extends %}` and blocks work as usual.

### Attributes the library writes

You don't write these; they're useful to know when reading the page or styling it.

| Attribute | On | Means |
|---|---|---|
| `u-component="name"` | A component's root | Which component it is |
| `u-data="{...}"` | A server-rendered root | The state it starts from, as JSON |
| `u-url="[...]"` | A root | Its `#[url]` fields |
| `u-child="key"` | A child's root | Its key in its parent |
| `u-id` | A root | Its id on this page |
| `u-lazy`, `u-props`, `u-parent` | A lazy child's placeholder | Which component to mount, with what props, under which parent |
| `u-placeholder` | Rendered HTML | A child that renders itself, left alone by the morph |
| `u-busy` | A root | One of its actions is running |
| `u-loading-active` | A `u-loading` element | It's showing (or, with `.remove`, hidden) |
| `u-is-offline` | `<html>` | The page can't reach the server |

## Rust macros and attributes

| Macro or attribute | On | Does | More |
|---|---|---|---|
| `#[derive(Component)]` | A struct with named fields, also `Serialize`, `Deserialize` and `Default` | Makes it a component | [Components](components.md) |
| `#[component(template = "templates/x.html")]` | The struct | Its template, relative to the crate's `Cargo.toml`, compiled into both builds. Required | [Components](components.md) |
| `#[component(name = "...")]` | The struct | Its name in `component("...")` and on the page; the struct's name in snake case unless given | [Components](components.md) |
| `#[component(layout = "...")]` | The struct | The Laravel view `page::<C>` renders it in, as `slot`; `layouts.app` unless given | [Server rendering](server-rendering.md#the-layout) |
| `#[url]` | A field | Read from the query string on the server, and kept in the address bar as it changes | [Properties](properties.md) |
| `#[reactive]` | A field of a child | Takes the parent's new value from the props on each parent render | [Nested components](nested-components.md) |
| `#[actions]` | The component's `impl` block | Its `pub fn`s and `pub async fn`s taking `&mut self` are actions the page calls. Arguments come from the page as JSON. An action returns nothing or `Result<(), E>` where `E: Into<ServerError>`. One block per component | [Actions](actions.md) |
| `async fn mount(&mut self)` | In the `#[actions]` block | Runs on the server before the first render (`page::<C>`, `mount::<C>`, lazy children, `testing::test`). Left out of the browser build. May return `Result<(), ServerError>` | [Lifecycle hooks](lifecycle-hooks.md) |
| `fn updated(&mut self, field: &str)`, or `async fn` | In the `#[actions]` block | Runs in the browser after `u-model` or `$set` changes a field, with its path, such as `form.email` | [Lifecycle hooks](lifecycle-hooks.md) |
| `#[on("name")]` | An action | Called when a component or the page's JavaScript dispatches `name`, with the payload as its argument | [Events](events.md) |
| `#[on("offline")]`, `#[on("online")]` | An action | Called when the page loses, and finds again, the server | [Offline](offline.md) |
| `#[on(changed = "topic")]` | An action | Called when the server calls `changed("topic")`. `{field}` in the topic is filled from the state | [Live updates](live-updates.md) |
| `#[on(push = "topic")]` | An action | Called with the data when the server calls `publish("topic", data)`. Needs the socket | [Live updates](live-updates.md#sending-the-data-itself) |
| `#[server]` | A free `async fn` returning `Result<T, ServerError>` | Runs on the server; the browser build calls it. Arguments and `T` must be serde types both builds have, and arguments need plain names | [Server functions](server-functions.md) |
| `unscripted_ui::start!(A, B, ...)` | Your components crate's `lib.rs`, once | The wasm's entry point: the components its pages may hold. Does nothing in the server build | [Installation](installation.md) |

## Functions

### In actions and server functions

In an action, in the browser, these act on the page at once. In a `#[server]` function they're
collected while it runs and sent back with its answer, over a `POST` or the socket, and the page
applies them when it arrives. In [tests](testing.md) they're recorded for the asserts. Anywhere
else on the server, there's no page to act on: they do nothing, and the log says so.

| Function | Does | More |
|---|---|---|
| `unscripted_ui::dispatch(name, payload)` | Calls every `#[on("name")]` action on the page with the payload, and fires a `name` `CustomEvent` on `window` with it as `detail` | [Events](events.md) |
| `unscripted_ui::dispatch_to::<C>(name, payload)` | The same, to components of type `C` only | [Events](events.md) |
| `unscripted_ui::navigate(url)` | Goes to the URL as `u-navigate` does, keeping the wasm | [Navigation](navigation.md) |
| `unscripted_ui::redirect(url)` | Sends the browser to the URL with a full load | [Navigation](navigation.md#redirecting) |

`unscripted_ui::topic(pattern, &state)`, in both builds, fills a topic pattern's `{field}`s from
a JSON state, as listeners do (see [Live updates](live-updates.md#topics-with-fields)).

### On the server

Server build only: call them from `#[server]` functions, `mount` hooks, handlers and setup.

| Function | Does | More |
|---|---|---|
| `Ui::new()` | The service provider: `POST`s and polling. Add it with `providers.add(...)` | [Installation](installation.md) |
| `.socket()` | One two-way socket per page instead | [WebSockets](websockets.md) |
| `.poll(ms)` | How often pages poll for changed topics without the socket; 5000 unless set | [Live updates](live-updates.md#how-pages-hear-about-it) |
| `.private(pattern, check)` | Topics matching `pattern` (`orders.{order}`) are heard only when `check(request, params)` resolves to `true` | [Live updates](live-updates.md#private-topics) |
| `unscripted_ui::page::<C>` | A route handler: the component as the whole page, in its layout | [Server rendering](server-rendering.md) |
| `unscripted_ui::mount::<C>(&request, props).await` | The component's HTML: `Default`, props, `#[url]` fields, then `mount`. For `with_html` | [Server rendering](server-rendering.md#in-your-own-handler) |
| `unscripted_ui::render(&component)` | A component's HTML as it is, without `mount` | [Server rendering](server-rendering.md#in-your-own-handler) |
| `unscripted_ui::request()` | The request the current `#[server]` function or `mount` hook runs with; over the socket, its handshake. Panics outside one | [Server functions](server-functions.md) |
| `unscripted_ui::validate(&form, "path").await` | Validates a Laravel form struct, naming errors by their path in the component (`form.title`) | [Forms](forms.md) |
| `unscripted_ui::stream(to, text)` | Sends text to the calling component's `u-stream="to"` element while the function runs | [Streaming](streaming.md) |
| `unscripted_ui::changed(topic)` | Tells every page listening to the topic that it changed | [Live updates](live-updates.md) |
| `unscripted_ui::changed_to_others(topic)` | The same, leaving out the socket that made the current call | [Live updates](live-updates.md) |
| `unscripted_ui::publish(topic, data)` | Sends the data to every page listening with `#[on(push = ...)]`. Needs the socket | [Live updates](live-updates.md#sending-the-data-itself) |
| `unscripted_ui::publish_to_others(topic, data)` | The same, leaving out the socket that made the current call | [Live updates](live-updates.md#sending-the-data-itself) |
| `unscripted_ui::on_disconnect(cleanup)` | In a call over the socket: runs `cleanup` (a `FnOnce() + Send`) when that socket closes, and returns `true`. Over a `POST` it's dropped without running, and returns `false` | [WebSockets](websockets.md#when-a-page-leaves) |

### Types

| Type | Has | More |
|---|---|---|
| `ServerError` | `status: u16`, `message: String`, `errors: BTreeMap<String, Vec<String>>`. `ServerError::new(status, message)`, `ServerError::invalid(field, message)` (a `422` with one field error), `is_offline()` (status 0). Converts from `laravel::Error` and Laravel's validation errors with `?` on the server | [Server functions](server-functions.md) |
| `Upload` | `token`, `name`, `size`, `content_type`. On the server: `verified_size()`, `verified_content_type()`, `bytes().await`, `store(directory).await`, `store_as(directory, name).await` | [File uploads](file-uploads.md) |
| `Component` | The trait `#[derive(Component)]` implements: `NAME`, `TEMPLATE`, `LAYOUT`, `URL`, `REACTIVE` | [Components](components.md) |
| `Actions`, `ActionResult`, `Listener` | What `#[actions]` implements and uses; `Actions::LISTENERS` lists a component's `#[on(...)]`s | [Actions](actions.md) |

### `unscripted_ui::testing`

Server build only. See [Testing](testing.md).

| Function or method | Does |
|---|---|
| `test::<C>(props).await` | A `Tested<C>`: the component from its `Default` with the props over it, after `mount` |
| `set(path, value).await` | Sets a field or path, as `u-model` does, and runs `updated` |
| `call(action, json!([args])).await` | Runs an action |
| `component()` | The component, to read |
| `html()` | What it renders |
| `failure()` | The last action's error, when it had no field errors |
| `assert_see`, `assert_dont_see` | The HTML has, or hasn't, the text |
| `assert_set(path, value)` | A field's value |
| `assert_has_errors(field)`, `assert_has_no_errors()` | Field errors from the last action |
| `assert_dispatched`, `assert_dispatched_with`, `assert_not_dispatched` | Events the last action dispatched |
| `assert_redirect(url)` | Where the last action redirected or navigated |

### The page's JavaScript

`ui.js` puts `window.Unscripted` on the page. These are for your own scripts:

| Function | Does | More |
|---|---|---|
| `Unscripted.dispatch(name, payload)` | Calls the components' `#[on("name")]` actions. It isn't fired back on `window`, so forwarding the page's own events is safe. Waits for the wasm if it hasn't started | [Events](events.md) |
| `Unscripted.dispatchTo(component, name, payload)` | The same, to components of that name only | [Events](events.md) |
| `Unscripted.navigate(url)` | Goes to the URL as `u-navigate` does | [Navigation](navigation.md) |
| `Unscripted.redirect(url)` | A full page load | [Navigation](navigation.md#redirecting) |
| `Unscripted.failed(status, message)` | Shows the error panel over the page, as a `5xx` from a server call does | [Server functions](server-functions.md) |

Events a component dispatches arrive on `window` as `CustomEvent`s, with the payload as
`detail`: `addEventListener('saved', (e) => ...)`.

`Unscripted.boot`, `render`, `busy`, `call`, `subscribe` and `event` are how the wasm talks to
`ui.js`; don't call them yourself.
