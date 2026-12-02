# Coming from Livewire

If you know Livewire, you know the shape of this already: a component is state plus a template,
the page calls its actions, and it renders again after each one. Many of the attribute names are
Livewire's with `u-` for `wire:`. What's different is the language (Rust and MiniJinja instead
of PHP and Blade) and, more importantly, **where the component runs.**

## Where the code runs

In Livewire, the component lives on the server. Each action sends the component's state to the
server, runs the method there, renders the template there, and sends back HTML.

Here, the component lives in the browser. Your components crate is compiled to WebAssembly, so
an action runs locally and the template renders locally, with no request at all, and keeps
working offline. When you need the server (a database, an email, a secret), you write a
`#[server]` function, and the action calls it and waits for the answer.

| | Livewire | Unscripted |
|---|---|---|
| A click or keystroke | A request, unless it's Alpine | Runs in the browser, no request |
| Rendering | On the server, for every update | In the browser; on the server only for the first page |
| Server code | Any method, with the component's state | Only `#[server]` functions, which get only their arguments |
| State | Sent to the server with each request, checksummed | Stays in the browser |
| Offline | Actions fail | Actions work; only server calls fail |
| First load | Light | Your components' `.wasm`, about 330 KB gzipped for six components, then cached |

### What follows from that

- **Server functions aren't methods.** A `#[server]` function is a free `async fn`. It can't
  see the component, because the component is in the browser, under the user's control. It gets
  only the arguments the action passes, and must check them as it would a form submission. See
  [server functions](server-functions.md) and [security](security.md).
- **Nothing is locked.** Livewire's checksum and `#[Locked]` stop the browser changing state.
  Here the browser owns all of it: every field the struct serializes is in the page, `pub` or
  not, and someone with dev tools can change any of it.
- **Actions can't touch the database.** Laravel isn't in the browser build, so an action can't
  call it. Put queries in `#[server]` functions and await them from the action.
- **Waiting is `.await`.** An action is a `pub async fn`, and waits on the server with
  `let todos = add_todo(title).await?;`. One action runs at a time per component; what the user
  does meanwhile waits its turn.
- **Templates render in both places,** the browser and (for the first page) the server, so they
  see only the component's state. There's no `auth()` or `route()` in a template, and no calling
  a method on the component: put what the template needs in fields. See
  [properties](properties.md#computed-values).
- **The crate is built twice.** Code that only the server has goes behind
  `#[cfg(not(target_arch = "wasm32"))]`, or inside a `#[server]` function's body. After a change,
  rebuild the `.wasm` and the app.

## Side by side

| Livewire | Unscripted |
|---|---|
| `php artisan make:livewire counter` | A struct with `#[derive(Component)]` and a template file, listed in `start!` |
| `<livewire:counter />`, `@livewire('counter')` | `{{ component("counter") }}` in a view, or `unscripted_ui::mount::<Counter>` in a handler |
| `Route::get('/counter', Counter::class)` | `route.get("/counter", unscripted_ui::page::<Counter>)` |
| A Blade view | A MiniJinja template, `#[component(template = "...")]` |
| `public $count` | A field, `pub count: i64` (serde) |
| `#[Locked]` | Not available: the browser can change any field |
| `#[Computed]` | A field you fill in actions, or a template filter |
| `#[Url]` | `#[url]` |
| `#[Reactive]` | `#[reactive]` |
| `wire:model.live` | `u-model` (live by default) |
| `wire:model.blur` | `u-model.lazy` |
| `wire:model.live.debounce.300ms` | Not available |
| `wire:click="save"`, `wire:submit="save"` | `u-on:click="save"`, `u-on:submit.prevent="save"` |
| `wire:keydown.enter` | `u-on:keydown.enter`; also `.ctrl`, `.outside`, `.window`... |
| `wire:key` | `u-key`; `key=` for a child component |
| `wire:loading`, `wire:target="save"` | `u-loading="save"`, with `.remove` and `.delay` |
| `wire:offline` | `u-offline` |
| `wire:poll.5s` | `u-poll.5s="refresh"` |
| `wire:init` | `u-init="load"` |
| `wire:confirm` | `u-confirm` |
| `wire:ignore` | `u-ignore` |
| `wire:transition` | `u-transition` (a fade) |
| `wire:dirty` | Not available |
| `wire:navigate`, `@persist` | `u-navigate`, `u-persist="name"` |
| `wire:stream` | `u-stream="name"`, with `unscripted_ui::stream("name", text)` in a server function |
| `mount()` | `async fn mount(&mut self)`, on the server |
| `updated($property)` | `fn updated(&mut self, field: &str)`, in the browser |
| `updatingX`, `updatedX` | Not available: match on `field` in `updated` |
| `$refresh`, `$set`, `$parent` | `$refresh`, `$set('field', value)`, `$parent.action()` |
| `$dispatch`, `$dispatchTo` in a template | `$dispatch('name', payload)`, `$dispatchTo('component', 'name', payload)` |
| `$this->dispatch('saved')` | `unscripted_ui::dispatch("saved", payload)` |
| `#[On('saved')]` | `#[on("saved")]` |
| `$this->redirect('/done')` | `unscripted_ui::redirect("/done")`; `navigate("/done")` for `navigate: true` |
| `#[Validate]`, `$this->validate()` | `ServerError::invalid`, or `unscripted_ui::validate(&form, "form")`, in a server function |
| `@error('title')` | `{% if error("title") %}{{ error("title") }}{% endif %}` |
| `WithFileUploads` | `u-model` on a file input fills an `Upload` field; a server function calls `.store(...)` |
| `#[Lazy]` | `component("stats", {...}, lazy=true, placeholder="Loading…")` |
| `<livewire:item :item="$item" :key="$item->id" />` | `{{ component("item", {"item": item}, key=item.id) }}` |
| Echo, `#[On('echo:...')]` | `#[on(changed = "topic")]` or `#[on(push = "topic")]`, with `changed` or `publish` on the server |
| `auth()` in a view | Fill a field in `mount`, or pass it as a prop |
| `Livewire::test(Counter::class)` | `unscripted_ui::testing::test::<Counter>(props)` |

## Things to unlearn

- **Don't put records in state as they are.** State is serialized to JSON and sent to the page,
  every field of it. Copy what the page may see into a small struct of its own, never a model
  with a password hash or an internal note.
- **Don't trust state in a server function.** Livewire's checksum stops users editing state.
  Here nothing does, and server functions don't see state anyway: pass what they need as
  arguments, then check it, and check who's asking with `unscripted_ui::request()`.
- **A failed call doesn't throw.** A server function returns `Result<T, ServerError>`. `?` in
  the action passes the error on, and validation errors show with `error("field")`. Match on the
  error to handle it yourself, for example to keep the user's input when they're offline.
- **Actions queue, they don't race.** A second click while an action waits on the server runs
  after it, not alongside it.
- **Big integers lose precision.** State, arguments and answers pass through JavaScript on their
  way, so integers above 2^53 (9,007,199,254,740,992) aren't exact. Send large ids as strings.
