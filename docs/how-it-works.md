# How it works

Your components crate is compiled twice, from the same source: once to WebAssembly, which runs
the components in the browser, and once natively, into your Laravel app, which renders the first
page and answers `#[server]` calls. A small script, `ui.js`, sits between the wasm and the page.

## The pieces

- **`unscripted-ui`** is the library: the `Component`, `#[actions]` and `#[server]` macros, the
  browser side (compiled only for `wasm32`) and the server side (compiled only natively). Both
  render templates with [MiniJinja](https://github.com/mitsuhiko/minijinja).
- **Your components crate** has `crate-type = ["cdylib", "rlib"]`: the `cdylib` is the `.wasm`,
  the `rlib` is what your app links.
- **`@mtjncn/runtime`** runs the `.wasm` (built for `wasm32-wasip1`) in the browser.
  `runtime/auto.js` finds the page's `<script type="application/rust" src="/app.wasm">` and
  starts it.
- **`ui.js`** handles what touches the page: `u-*` attributes, morphing, and talking to the
  server. The runtime can't construct a `WebSocket`, and it's slow at fine-grained DOM work, so
  that happens in plain JavaScript.
- **`Ui`**, the service provider, registers the routes, serves `ui.js` and the runtime, and adds
  the `unscripted_scripts()` and `component()` template functions.

## The two builds

The macros write each side's code under `#[cfg(target_arch = "wasm32")]`:

| | Browser build (`wasm32`) | Server build (native) |
|---|---|---|
| `#[derive(Component)]` | the template, compiled in with `include_str!` | the same, and registers the component |
| Actions | run | run only in [tests](testing.md) |
| `mount` hook | left out | runs before the first render |
| `updated` hook | runs after `u-model` | runs only in tests |
| `#[server]` function | its body replaced with a call to the server | the function as written, registered by name |
| `start!(...)` | the wasm's entry point | nothing |

That's why server-only code goes inside a `#[server]` function's body or `mount`, or under
`#[cfg(not(target_arch = "wasm32"))]`, and why server-only crates, such as `laravel-rust`, are
target-specific dependencies: the browser build never sees them.

## The registries

On the server, `#[derive(Component)]` and `#[server]` each add an entry to a registry with the
[`inventory`](https://crates.io/crates/inventory) crate, at link time. So the server knows every
component by name (for `component("name")` and lazy mounting), and every server function by
name, without a list to keep. A server function's name is its module path and its name, such as
`components::chat::post`.

In the browser there's no `inventory`, so `start!(Counter, Chat)` lists the components the
page may hold. A page with a component that isn't in the list says so in the console.

## The first render

`page::<C>`, `mount::<C>` or `render` build the component, run `mount` where it applies, and
render its template on the server. The root element gets `u-component` and `u-data`, the state
as JSON. Children render inline, each with its own `u-data` and a `u-child` key; lazy ones as a
placeholder. See [Server rendering](server-rendering.md).

## The wasm takes over

`ui.js` loads first, then the runtime starts the wasm, which calls `Unscripted.boot`. `ui.js`
gives each component element a `u-id`, and the wasm builds an instance of each from its
`u-data`. Each renders in the browser and is morphed over the server's HTML, which it matches.
From then on the state lives in the wasm.

## A click

1. `ui.js` listens for events on the document. On a click, each `u-on:click` from the target up
   to its component's root runs (until one has `.stop`), and the action's name and JSON
   arguments (`remove(3)`, `pick('red', {size: 2})`) are parsed in JavaScript.
2. It tells the wasm `{"kind": "call", "root": "u1", "method": "remove", "args": [3]}`, as JSON
   through one callback.
3. The wasm queues the action on that component's instance, runs it, renders the template with
   MiniJinja, and hands the HTML and the new state back with `Unscripted.render`.
4. `ui.js` morphs the HTML into the page and puts the state into `u-model` inputs.

`u-model` is the same, with `"kind": "set"`: the field is set, the `updated` hook runs with its
path, and the component renders once.

## Rendering and morphing

**A render after every action,** of the whole component, as in Livewire, rather than signals or
a virtual DOM. `ui.js` morphs the new HTML into the page: elements still there are kept, and only
what changed is updated, so focus, the caret and scroll positions survive. Elements in a list
are matched by `u-key`, `u-id` or `id`, and otherwise by position, so give list items a `u-key`.

- A child component renders itself. Its parent's render leaves a placeholder for it, which the
  morph skips, so a parent's render doesn't touch its children's elements.
- `u-ignore` leaves an element and everything in it alone.
- A focused `u-model` input isn't overwritten while what was typed in it hasn't reached the
  state yet, nor while what's typed already means the state's value (`4.` for `u-model.number`).
  When it is, as when another tab's edit arrives, the caret and selection stay with the text
  around them, and a textarea keeps its scroll.
- Elements with `u-transition` fade in and out.

## Actions one at a time

The wasm runs futures on a small single-threaded executor of its own: no threads, and no
timers. Each component instance has a queue.

- An action holds its component while it runs, including while it waits on the server. What
  arrives meanwhile, such as another click, typing, a dispatched event or a pushed topic, waits
  in the queue and runs after it, in order.
- **The component renders when the action finishes,** not while it waits. A field set before an
  `.await` shows only once the action is done. Show waiting with `u-loading="action"`, which
  `ui.js` turns on as the action starts.
- Different components run their actions independently.

## How server calls travel

In the browser build, a `#[server]` function's body becomes a call:

1. The arguments are converted to JSON, and the wasm passes
   `{"id": 7, "call": "components::save_count", "args": [3]}` to `Unscripted.call`.
2. `ui.js` sends it up the socket if it's open, or as a `POST` to `/unscripted/call`, with the
   CSRF token and the message as one JSON-encoded string under `update` (Laravel's input
   middleware would trim strings and turn `""` into `null` otherwise).
3. The server finds the function by name, reads each argument into its type (a `422` if one
   doesn't fit), runs it with `unscripted_ui::request()` set to the request, and answers
   `{"id": 7, "ok": 3}` or `{"id": 7, "err": {...}}`, with `"effects"` if the function called
   `dispatch`, `dispatch_to`, `redirect` or `navigate`.
4. `ui.js` hands the answer to the wasm, which wakes the waiting action with `Ok(T)` or a
   `ServerError`, then applies the effects. If the server can't be reached, it's a
   `ServerError` with status 0.

Over a `POST`, [streamed text](streaming.md) comes with the answer; over the socket, it comes as
it's sent. `changed` and `publish` reach pages by polling `/unscripted/changes` or down the
socket (see [Live updates](live-updates.md)).

## Routes

All in the `web` group:

| Route | For |
|---|---|
| `POST /unscripted/call` | a `#[server]` call, and lazy mounting |
| `POST /unscripted/changes` | polling for changed topics |
| `POST /unscripted/upload` | files from `u-model` on a file input |
| `GET /unscripted/socket` | the socket, with `Ui::new().socket()` only |
| `/vendor/unscripted/...` | `ui.js` and the runtime |

## Limits

- **The wasm's size.** The example's six components come to about 330 KB gzipped, plus the
  runtime. `scripts/build-wasm.sh` shrinks it with `wasm-opt` when Binaryen is installed. Each
  dependency you add to the browser build adds to it.
- **Nothing responds until the wasm starts.** The page shows the server's HTML at once; clicks
  and typing before the wasm has started wait, and reach their components once it has.
  [`u-navigate`](navigation.md) keeps it running on later pages.
- **State is visible and editable** in the browser, private fields included. See
  [Security](security.md).
- **State goes through JSON,** and through JavaScript's numbers on the way: integers beyond 2^53
  lose precision, in state and in server answers. `usize` is 32 bits in the browser.
- **Synchronous work blocks the page.** The wasm runs on the browser's main thread, so a long
  loop in an action freezes the page until it ends. There's no worker thread to move it to. A
  `u-loading` that names the action is painted before it starts (see
  [Loading states](loading-states.md#work-in-the-browser-that-takes-a-while)).
- **One action at a time per component,** and no render until it finishes (see above).
- **Broadcasting is one process.** `changed` and `publish` reach the pages of this server
  process only; there's no shared bus such as Redis yet.
- **The wasm and the server must match.** Server functions are called by name with JSON
  arguments, so a page still running an old wasm after a deploy can call a function that's been
  renamed (`404`) or changed (`422`). `unscripted_scripts("/app.wasm")` uses the path you give;
  add a version to it, such as `/app.wasm?v=42`, so browsers fetch the new build.
- **The morph is simple:** keyed by `u-key`, `u-id` or `id`, otherwise by position.
- **Browsers:** tested by hand in Chromium, through the example. The browser side has no
  automated tests yet.
