# Properties

A component's fields are its state. The template sees each one as a variable, and the
component renders again whenever an action changes one. State is plain serde: whatever the
struct serializes is what the template sees, what the server sends the browser, and what
`u-model` can write.

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/todos.html")]
pub struct Todos {
    pub draft: String,          // bound to an input with u-model
    pub todos: Vec<Todo>,       // filled by mount and actions
    filter: Filter,             // private in Rust, but still state
}
```

## State is serde

Each field needs a type that's `Serialize`, `Deserialize` and `Default`, and that both builds
have: numbers, `String`, `bool`, `Option`, `Vec`, maps, and your own structs and enums deriving
serde. The template sees fields as serde serializes them, so `#[serde(rename = "...")]` changes
a field's name in the template and in `u-model` too, and an enum looks like its serde form.

**Everything serialized goes to the browser.** The server renders the first page and writes the
state into the page's HTML as JSON, where anyone can read it; from then on, it lives in the
browser, where anyone with dev tools can change it. Rust's `pub` makes no difference: a private
field is serialized, sent and settable like any other. So:

- Put in state only what the user may see.
- Treat what an action sends a [server function](server-functions.md) as user input, however
  your template got it.

A few things to know about types:

- **Prefer `u64` and `i64` to `usize`.** The browser build is 32-bit, so a `usize` there tops out
  at 4,294,967,295, and a bigger one from the server won't deserialize.
- **Integers above 2^53 aren't exact.** State passes through JavaScript's JSON on its way to the
  browser, so send large ids (a Snowflake id, say) as strings.
- **`Option::None` is `none` in the template:** `{% if photo %}`, or
  `{{ live if live is not none else "nothing yet" }}`.

## Changing state

Change a field in an action and the component renders again when the action finishes:

```rust
#[actions]
impl Todos {
    pub fn clear(&mut self) {
        self.draft.clear();
    }
}
```

`u-model` and `$set` write a field from the page, as JSON, and render. A path writes inside a
field: `u-model="form.title"`, `$set('items.0.done', true)`. A value that doesn't fit the field's
type is refused with an error in the console, and the state stays as it was. See
[forms](forms.md) and [actions](actions.md#actions-the-page-knows).

## Props from the page

Props are values the page gives a component as it starts: a map, by field name, set over the
component's `Default`.

```html
{{ component("todos", {"title": "Groceries", "list": 3}) }}
```

```rust
let html = unscripted_ui::mount::<Todos>(&request, json!({ "title": "Groceries", "list": 3 })).await?;
```

There's nothing to declare: a prop is a field. A key the struct doesn't have is ignored, and a
value that doesn't fit its field's type fails the render. Props apply only as the component
starts; after that, the component owns its state, unless a field is `#[reactive]`.

`page::<C>` gives no props: the component starts from its `Default`, its `#[url]` fields and its
`mount` hook.

## In the query string

`#[url]` keeps a field in the address bar's query string, so a reload or a shared link starts
from it:

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/search.html")]
pub struct Search {
    #[url]
    pub q: String,      // ?q=milk
    #[url]
    pub page: u32,      // ?page=2
    results: Vec<Product>,
}
```

- **On the server,** `page::<C>` and `mount::<C>` read the field from the query string, by its
  name, before `mount` runs, so `mount` can load the matching results. A number field takes
  `?page=2`, a `bool` takes `1` or `true`, a `String` takes the text, and a `Vec` or a struct
  takes JSON. A value that doesn't parse, such as `?page=abc`, leaves the default.
- **In the browser,** the address bar follows the field as it changes, with
  `history.replaceState`. An empty string, `false` or `none` is left out of the address.

Limits:

- An `Option` field is read as text, so only `Option<String>` works with `#[url]`. An
  `Option<u32>` fails the whole page with a 500 when its parameter is in the address. Give a
  number a default instead (`page: u32`, with `0` meaning "none").
- Only components mounted with `page::<C>` or `mount::<C>` read it. A child from `component(...)`
  in a template or a view, lazy or not, starts without it.

## From a parent

A [nested component](nested-components.md) keeps its own state when its parent renders again: the
props it started with don't follow the parent. Mark a field `#[reactive]` to make it follow:

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/badge.html")]
pub struct Badge {
    #[reactive]
    count: u32,         // the parent's latest value, on each of its renders
    label: String,      // set once, as the badge starts
}
```

```html
{{ component("badge", {"count": count, "label": "Items"}, key="badge") }}
```

When the parent renders with a different value for a reactive prop, the child takes it and
renders again. The child's other fields stay as they are, and its `updated` hook isn't called.

## Fields the browser doesn't get

`#[serde(skip)]` leaves a field out of the JSON, so the browser and the template never see it.
But the state goes through JSON more often than you'd think, and a skipped field comes back as
its `Default` each time:

- when the server sends the first page, so the browser starts with the default;
- each time `u-model` or `$set` changes a field;
- each time a parent's `#[reactive]` prop changes.

An action keeps it, because an action changes the component in place. So a skipped field is
only good for something you can rebuild at any moment, not for something that must last.

## Keeping data out of state

Big data (a parsed file, a document, an image) and secrets (a private key made in the browser)
don't belong in state: state is serialized to JSON on every render, and sent to the page's
JavaScript. Keep them in a `thread_local!` in the browser build instead, and keep only what the
template shows in state:

```rust
use std::cell::RefCell;

thread_local! {
    /// This tab's secret key. The browser runs the wasm on one thread, so this is the whole page's.
    static SECRET: RefCell<Option<SecretKey>> = const { RefCell::new(None) };
}

#[actions]
impl SecretChat {
    pub fn start(&mut self) {
        let secret = SecretKey::generate(&mut OsRng);
        self.public_key = encode(secret.public_key());      // state: shown, and sent to the server
        SECRET.with(|s| *s.borrow_mut() = Some(secret));    // not state: never leaves the wasm
    }
}
```

A thread-local in the browser build:

- lasts as long as the page, and across [`u-navigate`](navigation.md) visits, which don't reload
  the WebAssembly; a reload starts it again;
- is shared by every component on the page: key it by something (a room, an id) if a page can
  have more than one;
- isn't on the server. The server build compiles it too, but its renders and `mount` hooks see an
  empty one, so the first page must render without it.

## Computed values

A template can't call the component's methods: it sees only serialized state. For a value worked
out from other fields, either compute it in the template, if MiniJinja's filters can:

```html
<p>{{ todos|rejectattr("done")|list|length }} left</p>
```

or keep it in a field, and recompute it wherever its inputs change, with a helper in a plain
`impl` block:

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/cart.html")]
pub struct Cart {
    pub items: Vec<Item>,
    total: String,          // "$12.50", for the template
}

#[actions]
impl Cart {
    async fn mount(&mut self) {
        self.items = load_items().await.unwrap_or_default();
        self.refresh();
    }

    fn updated(&mut self, _field: &str) {
        self.refresh();
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
        self.refresh();
    }
}

impl Cart {
    fn refresh(&mut self) {
        let cents: u64 = self.items.iter().map(|item| item.cents * item.quantity).sum();
        self.total = format!("${}.{:02}", cents / 100, cents % 100);
    }
}
```

The computed field is state like any other: it's sent to the page, and the browser could change
it. Never send it back to the server as the truth; send the inputs, and let the server work it
out again.
