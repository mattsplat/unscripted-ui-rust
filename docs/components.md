# Components

A component is a Rust struct (its state), a MiniJinja template that shows it, and an
`#[actions]` block with the methods the page calls. It lives in your components crate, which is
compiled for the browser, where the component runs, and for the server, which renders the first
page.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, actions};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/greeter.html")]
pub struct Greeter {
    pub name: String,
}

#[actions]
impl Greeter {
    pub fn clear(&mut self) {
        self.name.clear();
    }
}
```

```html
<div>
    <input u-model="name" placeholder="Your name">
    <p>Hello, {{ name or "stranger" }}!</p>
    <button u-on:click="clear">Clear</button>
</div>
```

## The struct

A component is a struct with named fields that derives four traits:

- **`Serialize` and `Deserialize`**: its state goes from the server to the browser as JSON, and
  the template sees it serialized. See [properties](properties.md).
- **`Default`**: a component starts from its `Default`, with any props set over it.
- **`Component`**: registers it, and reads `#[component(...)]`.

It also needs an `#[actions]` block, even an empty one (`#[actions] impl Greeter {}`): that's
what implements its actions and hooks, and a component without one doesn't compile. See
[actions](actions.md).

A component must be `Send`, so its fields can't hold an `Rc` or a `RefCell`. Its fields must
be types both builds have.

Then list it in `start!` in your crate's `lib.rs`, so the browser build knows it:

```rust
unscripted_ui::start!(Greeter, Counter, Todos);
```

## `#[component(...)]`

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/search.html", name = "product_search", layout = "layouts.shop")]
pub struct Search {
    pub query: String,
}
```

| | |
|---|---|
| `template` | Required. The template's path, relative to the crate's `Cargo.toml`. It's compiled into both builds |
| `name` | Its name on the page and in `component("...")`. The struct's name in snake case unless given |
| `layout` | The Laravel view `page::<C>` renders it in, which outputs it with `{{ slot }}`. `layouts.app` unless given |

Because the template is compiled in, editing it means rebuilding both the `.wasm` and the app.
See [installation](installation.md#building-the-webassembly).

## The template

Templates are [MiniJinja](https://docs.rs/minijinja), a Rust take on Jinja2. The template sees
each serialized field of the component as a variable:

```html
<section>
    <h2>{{ title }}</h2>
    {% if todos %}
        <ul>
            {% for todo in todos %}
                <li u-key="{{ todo.id }}" class="{{ 'done' if todo.done }}">{{ todo.title }}</li>
            {% endfor %}
        </ul>
        <p>{{ todos|length }} todos, {{ todos|rejectattr("done")|list|length }} left</p>
    {% else %}
        <p>Nothing yet.</p>
    {% endif %}
    {% if error("title") %}<p class="error">{{ error("title") }}</p>{% endif %}
</section>
```

- **One root element.** The template renders one element, with everything else inside it.
  The root gets the attributes that tie it to the component (`u-component`, `u-data`, `u-id`),
  and the browser keeps only the first element: anything after it is lost on the first render
  in the browser.
- **Every value is escaped,** as in Laravel's views. `{{ html|safe }}` outputs a value as it is:
  use it only for HTML you made yourself.
- **Two functions are added:** `error("field")`, the field's first validation message from the
  last failed action (see [server functions](server-functions.md#errors)), and
  `component(...)`, a [nested component](nested-components.md).
- **The template sees only state.** There's no `self`, no calling the component's methods, and
  no Laravel helpers: compute what the template shows into fields (see
  [properties](properties.md#computed-values)). A field can't be called `error` or `errors`:
  those names are the field errors, and `#[derive(Component)]` says so at compile time.
- **What MiniJinja's builtins give works:** `if`, `for` (with `loop.index` and `else`), `set`,
  `macro` and `call`, filters such as `length`, `default`, `join`, `upper`, `selectattr` and
  `rejectattr`, `tojson` and `urlencode`, `break` and `continue`, and tests. `include`,
  `extends` and `import` work with another component's template, by its name. The browser has
  the same features as the server, so a template that renders on one renders on the other.

`u-*` attributes wire the template to the component: `u-on:click`, `u-model`, `u-loading` and
the rest. See [actions](actions.md), [forms](forms.md) and the
[reference](reference.md#template-attributes).

## Putting it on a page

There are four ways, all on the server, which renders the component's first HTML so the page
arrives with it. The browser takes over once the WebAssembly has loaded. Every page that shows
components needs [the scripts](installation.md#the-layout) in its layout.

### As a whole page

```rust
route.get("/search", unscripted_ui::page::<Search>);
```

`page::<C>` is a route handler. It starts the component from its `Default`, reads its
[`#[url]` fields](properties.md#in-the-query-string) from the query string, runs its
[`mount` hook](lifecycle-hooks.md), and renders it into its layout as `{{ slot }}`.

### In a handler, with props

```rust
async fn home(request: Request) -> laravel::Result<View> {
    let todos = unscripted_ui::mount::<Todos>(&request, json!({ "list": 3 })).await?;
    Ok(view("home", ()).with_html("todos", todos))
}
```

`mount::<C>` does what `page::<C>` does, with props set over the `Default`, and returns the
HTML for your view, which outputs it with `{{ todos }}`. A failure in `mount` becomes the
request's error, with its status.

### A value you built

```rust
let mut chat = Chat::default();
chat.room = "lobby".into();
let html = unscripted_ui::render(&chat)?;
Ok(view("home", ()).with_html("chat", html))
```

`render` renders the component as it is. Its `mount` hook doesn't run.

### In a view

```html
{{ component("todos", {"list": 3}) }}
```

`component(...)` works in your Laravel views as in component templates. It renders the
component from its `Default` with the props, but doesn't run `mount` (a template can't wait),
and doesn't read `#[url]` fields. For a component that loads data, use `mount::<C>` in the
handler, or `lazy=true` (see [nested components](nested-components.md)).

The same component can be on a page more than once; each copy has its own state.

## Naming

A component's name is its struct's name in snake case: `Counter` is `counter`, `TodoList` is
`todo_list`. The name is how the page and the server refer to it: in `component("todo_list")`,
in `$dispatchTo('todo_list', ...)`, and in the `u-component` attribute of its root element.

A run of capitals is one word, so `HTMLPreview` is `html_preview`, and a capital after a digit
stays with it, so `Outpost2D` is `outpost2d`. For another name, give your own:

```rust
#[component(template = "templates/preview.html", name = "preview")]
pub struct HTMLPreview { /* ... */ }
```

Names must be unique in your app, and a page's components must all be in the `.wasm` it loads.

## Errors

A template that fails to render (a syntax error, or a missing root element) fails on the server
as a 500, and in the browser as an error in the console naming the component:
`todos's template: ...`. The page keeps what it showed last.
