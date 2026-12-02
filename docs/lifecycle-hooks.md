# Lifecycle hooks

A component has two hooks, written in its `#[actions]` block: `mount` runs on the server before
the first render, and `updated` runs in the browser after `u-model` changes a field. For work
when an element appears in the browser, a template has `u-init`.

```rust
#[actions]
impl Search {
    async fn mount(&mut self) {}               // on the server, before the first render
    fn updated(&mut self, field: &str) {}      // in the browser, after u-model writes a field
}
```

| Hook | Runs | When |
|---|---|---|
| `async fn mount(&mut self)` | On the server | Once, before the first render, with `unscripted_ui::mount`, `page::<C>`, a lazy child, or `testing::test` |
| `fn updated(&mut self, field: &str)`, or `async fn` | In the browser | After `u-model`, `$set` or an upload writes a field, with its path, such as `form.email` |
| `u-init="action"` in a template | In the browser | Once, when the element first appears |

Neither hook needs to be `pub`. Both may return `()` or `Result<(), ServerError>`.

## mount

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/orders.html")]
pub struct Orders {
    pub status: String,
    orders: Vec<OrderRow>,
}

#[actions]
impl Orders {
    async fn mount(&mut self) -> Result<(), ServerError> {
        self.orders = list_orders(self.status.clone()).await?;
        Ok(())
    }
}
```

- **It runs on the server**, once, before the first render: when a handler calls
  `unscripted_ui::mount::<C>`, for a route to `page::<C>`, for a [lazy child](nested-components.md#lazy-children)
  as it appears, and in [tests](testing.md) with `testing::test`.
- **It's left out of the browser build**, so its body can use what only the server has: the
  database, Laravel, `unscripted_ui::request()` for the user, and `#[server]` functions, which
  on the server are the functions as written. Put server-only `use` lines inside its body.
- **It must be `async`.** A plain `fn mount` doesn't compile.
- It sees the component's `Default`, the props over it, and its `#[url]` fields from the query
  string. A lazy child's `mount` runs in a server call rather than the page's request; the
  browser sends the page's query string with it, so its `#[url]` fields are read too.
- **It doesn't run** for `unscripted_ui::render(&value)`, which renders a value as it is, or for
  a child put on the page with `component(...)` without `lazy=true`: a template can't wait. It
  never runs in the browser.
- An error from it fails the page's request with its status. For a lazy child, the console says
  so and the placeholder stays.

## updated

```rust
#[actions]
impl Search {
    async fn updated(&mut self, field: &str) -> Result<(), ServerError> {
        if field == "query" {
            self.results = search(self.query.clone()).await?;
        }
        Ok(())
    }
}
```

- It runs in the browser after `u-model` (or `$set`, or a [file upload](file-uploads.md)) has
  written a field. The component renders once, after the hook, so what it computes shows with
  the change.
- **It gets the path that changed.** A change to `u-model="form.email"` calls
  `updated("form.email")`. For the top-level field, split it:
  `field.split('.').next()`.
- It doesn't run when an action changes a field, or when a parent changes a
  [`#[reactive]`](nested-components.md#reactive-props) prop.
- An error with field errors shows them with `error("field")`, in place of the others.
  Returning `Ok` leaves the other fields' errors, the server's included; the changed field's
  own were cleared when it was set. See [Forms](forms.md#showing-errors).
- An `async` hook may call the server, as above. While it waits it holds the component, so the
  next keystroke waits for it, and then runs the hook again. While it runs, the component has
  `u-busy`, and `u-loading` naming the field (`u-loading="query"`) shows. See
  [Loading states](loading-states.md).

## u-init

```html
<section u-init="generate">...</section>
```

`u-init` calls the action once, just after the element first appears in the browser: when the
WebAssembly starts, for what the server rendered, or when a later render adds the element. With
no action, it renders again. `mount` can't reach the browser, so this is the place for work that
must happen there, such as asking the page's JavaScript for something.

## The order things run in

1. **On the server:** the component's `Default`, then the props, then `#[url]` fields from the
   query string, then `mount`, then the first render, with the state written into the HTML.
2. **In the browser:** the WebAssembly starts and takes each component's state from the page,
   parents before children. Each renders, then its `u-poll` timers and `u-init` actions start,
   and lazy children wait to be seen.
3. **On a `u-model` change:** the field is set and its own errors cleared, `updated` runs, and
   the component renders.
4. **On an action:** the component is marked busy, the action runs, its field errors are kept or
   cleared, and the component renders. One action runs at a time on a component; what comes
   meanwhile waits its turn.

## Not here, compared to PHP

- **No `mounted`, `unmounted`, `rendering` or `rendered`.** Nothing runs when a component appears
  in or leaves the browser, or around a render. Use `u-init` for the first, and the page's
  JavaScript, with [events](events.md), for work on the DOM.
- **No `updating<Name>` or `updated<Name>`.** There's one `updated`, after the change, with the
  path that changed and no value.
- **No `failed`.** A failed action's field errors show with `error()`, a `5xx` shows in a panel
  over the page, and anything else goes to the console. To handle an error yourself, `match` on
  the server function's result in the action.
- **No timers or loaders.** Use [`u-poll`](polling.md) for a timer, and `mount`, or an action
  that calls a `#[server]` function, to load data.
