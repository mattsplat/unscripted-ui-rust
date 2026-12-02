# Server rendering

Every component arrives in the page as HTML the server rendered, with the same template and the
same MiniJinja the browser uses. People see the page at once, before the WebAssembly has loaded,
and the wasm then takes over the HTML that's there.

## A component as the page

```rust
route.get("/search", unscripted_ui::page::<Search>);
```

`unscripted_ui::page::<C>` is a route handler. It builds the component from its `Default`, reads
its [`#[url]` fields](properties.md) from the query string, runs its `mount` hook, and renders it
inside its layout.

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/search.html", layout = "layouts.app")]
pub struct Search {
    #[url]
    pub q: String,
    results: Vec<String>,
}

#[actions]
impl Search {
    /// On the server, before the first render. `q` has come from the address bar.
    async fn mount(&mut self) {
        self.results = find(&self.q).await;
    }
}
```

## The layout

The layout is an ordinary Laravel view, `layouts.app` unless `#[component(layout = "...")]`
names another. `page::<C>` gives it one variable, `slot`, the component's HTML:

```html
<!-- resources/views/layouts/app.html -->
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>{% block title %}My app{% endblock %}</title>
</head>
<body>
    <nav><a u-navigate href="/">Home</a> <a u-navigate href="/search">Search</a></nav>
    <main>{% block content %}{{ slot }}{% endblock %}</main>
    {% block scripts %}{% endblock %}
    {{ unscripted_scripts("/app.wasm") }}
</body>
</html>
```

To give a page its own title, styles or scripts, point its component at a view of its own that
extends the shared layout and fills its blocks. The `content` block keeps its default,
`{{ slot }}`:

```rust
#[component(template = "templates/editor.html", layout = "demos.editor")]
pub struct Editor { /* ... */ }
```

```html
<!-- resources/views/demos/editor.html -->
{% extends "layouts.app" %}

{% block title %}Collaborative editor{% endblock %}

{% block scripts %}
<script>/* this page's own JavaScript */</script>
{% endblock %}
```

The layout gets nothing but `slot`. For a page that needs other data in its view, use a handler
of your own with `mount`.

## In your own handler

```rust
use serde_json::json;

async fn home(request: Request) -> laravel::Result<View> {
    let todos = unscripted_ui::mount::<Todos>(&request, json!({ "list": 3 })).await?;
    let counter = unscripted_ui::render(&Counter::default())?;
    Ok(view("home", ()).with_html("todos", todos).with_html("counter", counter))
}
```

```html
{% extends "layouts.app" %}
{% block content %}
    {{ todos }}
    {{ counter }}
{% endblock %}
```

| Function | Starts from | `#[url]` fields | `mount` hook |
|---|---|---|---|
| `page::<C>` (a route handler) | `Default` | read from the query string | runs |
| `mount::<C>(&request, props)` | `Default`, with `props` (a map, by field) over it | read from the query string | runs |
| `render(&value)` | the value you built | not read | doesn't run |
| `{{ component("name", props) }}` in a view or template | `Default`, with `props` over it | not read | doesn't run |

Put the same component on a page twice, and each copy is its own instance with its own state.

A `mount` that returns an error fails the page with the error's status, as a handler would.

## Mount runs before the first HTML

`async fn mount(&mut self)` in the `#[actions]` block runs on the server, after the props and
`#[url]` fields are in and before the template renders. It can wait on the database and other
server-only code, because it isn't compiled into the browser build. It may return
`Result<(), ServerError>`. Inside it, `unscripted_ui::request()` is the request: the page's (its
URL, cookies and a few headers), or for a lazy component, the call that mounts it.

It runs for `page::<C>`, `mount::<C>`, [lazy components](#lazy-components) and
[`testing::test`](testing.md). It doesn't run for `render`, or for a child a template mounts
with `component(...)`: a template can't wait.

It never runs in the browser, so there's no hook for "the wasm has taken over". Use
`u-init="action"` on an element for something to do once it's on screen
(see [Polling](polling.md)).

## The state in the page

The component's root element carries what the browser needs to take over:

```html
<section u-component="search" u-data="{&quot;q&quot;:&quot;ap&quot;,&quot;results&quot;:[&quot;apple&quot;,&quot;apricot&quot;]}" u-url="[&quot;q&quot;]">
    ...
</section>
```

- `u-component` is its name, `u-data` its whole state as JSON, and `u-url` its `#[url]` fields.
  Children rendered with it carry `u-child`, their key.
- **The whole state is in the HTML,** private fields included: anyone can read it with "view
  source". Keep what the user mustn't see out of the struct (see [Security](security.md)).
- **State must round-trip through JSON,** from the server to the browser and on every render.
  Fields serde skips start from their `Default` in the browser. Keep numbers in state within
  JavaScript's safe integer range (2^53): `ui.js` reads the state with `JSON.parse` before the
  wasm gets it. And `usize` is 32 bits in the browser's wasm32 build.
- **The template needs one root element,** which these attributes go on.

## When the wasm arrives

The runtime (`runtime/auto.js`, which `unscripted_scripts()` loads) starts your wasm, and
`start!` hands it the components it knows. Then:

1. `ui.js` gives each component on the page an id, and the wasm builds each one from its
   `u-data`, parents before children.
2. Each renders in the browser, and `ui.js` morphs the result over the server's HTML. It's the
   same template with the same state, so nothing visible changes: elements stay where they are.
3. `u-model` inputs are filled from the state, `u-init` actions run, `u-poll` timers start,
   lazy placeholders on screen start loading, and the components' topics are sent to the
   server.

## Until the wasm loads

The HTML is there but nothing works yet: clicks and typing aren't sent to the components, and
are lost. A `u-model` input shows only what the template writes into it, so add
`value="{{ q }}"` to one that should show its value before the wasm starts. After the first
visit the wasm comes from the browser's cache, and with [`u-navigate`](navigation.md) it stays
loaded between pages.

## Lazy components

To leave a slow component out of the first render, mount it lazily:

```html
{{ component("weather", {"city": city}, lazy=true, placeholder="Loading the weather…") }}
```

```rust
#[actions]
impl Weather {
    /// Slow on purpose: it waits on another service.
    async fn mount(&mut self) {
        self.forecast = forecast_for(&self.city).await;
    }
}
```

The page shows a `<div>` holding the placeholder. Once that's on screen, and the wasm is
running, the browser asks the server to mount the component: `Default`, the props, its `#[url]`
fields from the page's query string, then its `mount` hook. The state comes back, and the browser renders it in the placeholder's place. After
that it's an ordinary child, and keeps its state when its parent renders again.

- The placeholder is text, escaped, unless the template marks it safe:
  `placeholder="<span class=\"spinner\"></span>"|safe`, or a value made with `|safe`.
- The request is a call to the server, so it needs the network. Offline, the placeholder stays.
- A lazy child loads wherever it first appears: in a page from the server, or when its parent
  renders in the browser. The server mounts it with the props the browser sends, so its `mount`
  hook is a public endpoint. See [Security](security.md#mount-hooks).
