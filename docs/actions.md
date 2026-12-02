# Actions

An action is a public method in the component's `#[actions]` block. The page calls it with
`u-on`, it runs in the browser, and the component renders again when it finishes.

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
}

#[actions]
impl Counter {
    pub fn add(&mut self, by: Option<i64>) {
        self.count += by.unwrap_or(1);
    }
}
```

```html
<div>
    <button u-on:click="add">+1</button>
    <button u-on:click="add(10)">+10</button>
    <span>{{ count }}</span>
</div>
```

## `#[actions]`

`#[actions]` goes on one `impl` block per component. In it:

- **Every `pub fn` and `pub async fn` that takes `self` is an action**, callable from the page
  by name. Take `&mut self` to change state.
- **`mount` and `updated` are hooks,** not actions, whatever their visibility. `mount` runs on
  the server before the first render; `updated` runs in the browser after `u-model` changes a
  field. See [lifecycle hooks](lifecycle-hooks.md).
- **Other functions** (private ones, or ones without `self`) are left alone, and the page can't
  call them.

An action must return `()` or a `Result<(), E>` (see
[return types and errors](#return-types-and-errors)), so a public helper that returns something
else won't compile in this block. Put helpers in a plain `impl` block of their own:

```rust
#[actions]
impl Todos {
    pub fn remove(&mut self, id: u64) {
        self.todos.retain(|todo| todo.id != id);
        self.recount();
    }
}

impl Todos {
    fn recount(&mut self) {
        self.left = self.todos.iter().filter(|todo| !todo.done).count() as u64;
    }
}
```

## Calling actions

`u-on:<event>="action"` calls the action when the event happens on the element, or on anything
inside it. The events are `click`, `dblclick`, `submit`, `input`, `change`, `keydown`, `keyup`,
`focus` and `blur`; with `.window`, also `resize` and `scroll`. Other DOM events aren't listened
to.

Arguments go in parentheses, as JSON: numbers, `true`, `false`, `null`, arrays, objects, and
strings. Strings may be in single quotes, which is easier inside an attribute, and object keys
may be bare:

```html
<button u-on:click="move(1, -1)">↘</button>
<button u-on:click="remove({{ todo.id }})">×</button>
<button u-on:click="show('done')">Done</button>
<button u-on:click="pick('red', {size: 2})">Red</button>
```

Each argument is deserialized into the action's parameter type, in order. A missing argument
is `null`, so an `Option` parameter may be left out (`add` above). An argument that doesn't fit
its parameter fails the action with an error in the console.

Values from state are best passed as ids, as with `remove({{ todo.id }})`. A string from state
in an attribute breaks if it has a quote in it: pass the id, and look the string up in the
action.

An element's handlers run from the element that fired the event up to the component's root, so
a click on a button inside a `u-on:click` row runs both. `.stop` stops it there. An element can
have more than one handler for an event, each with its own modifiers: `u-on:keydown.enter` and
`u-on:keydown.escape`.

## Modifiers

| | |
|---|---|
| `.prevent` | `preventDefault()` first. A form needs it: `u-on:submit.prevent="save"` |
| `.stop` | `stopPropagation()`, and no handlers further up run |
| `.self` | Only when the event is on this element, not something inside it |
| `.once` | Only the first time |
| `.window` | Listens on the whole window: `u-on:keydown.window.escape="close"` |
| `.outside` | A click outside the element, for closing menus: `u-on:click.outside="close"` |
| Keys | `.enter`, `.escape`, `.space`, `.tab`, `.up`, `.down`, `.left`, `.right`, `.delete`, `.backspace`, or one character: `.k` |
| Modifier keys | `.ctrl`, `.shift`, `.alt`, `.meta`, combined: `u-on:keydown.ctrl.k="search"` |

`.outside` ignores elements that are hidden.

## Asking first

```html
<button u-on:click="delete" u-confirm="Delete this list?">Delete</button>
```

The browser asks; if the answer is no, nothing happens.

## Waiting for the server

An action that calls a [server function](server-functions.md) is a `pub async fn`, and awaits
it:

```rust
#[actions]
impl Notes {
    pub async fn save(&mut self) -> Result<(), ServerError> {
        let id = store_note(self.title.clone(), self.body.clone()).await?;
        unscripted_ui::redirect(&format!("/notes/{id}"));
        Ok(())
    }
}
```

- **One action at a time.** While an action waits, it holds its component: what happens
  meanwhile (another click, typing in a `u-model` input) waits its turn, in order, and runs when
  it's done. Nothing is dropped. Other components on the page aren't held.
- **Showing it.** `u-loading="save"` shows an element only while `save` runs, and the
  component's root has a `u-busy` attribute while any action runs. See
  [loading states](loading-states.md).
- **Forms lock.** While a form's `u-on:submit` action runs, its text fields are read-only and
  its buttons and other controls disabled, so it can't be sent twice.
- **Several calls** run one after another with `.await`. Nothing batches them.

## Actions the page knows

Besides the component's own actions, `u-on` (and `u-init` and `u-poll`) can call:

| | |
|---|---|
| `$refresh` | Renders the component again |
| `$set('field', value)` | Sets a field (or a path, such as `'form.title'`), as `u-model` would, then runs `updated` |
| `$parent.action(...)` | Calls an action of the component this one is inside. See [nested components](nested-components.md) |
| `$dispatch('name', payload)` | Sends an event to the components that listen with `#[on("name")]`, and to the page as a `window` event |
| `$dispatchTo('component', 'name', payload)` | The same, to components with that name only |

```html
<button u-on:click="$set('tab', 'settings')">Settings</button>
<button u-on:click="$parent.close">Done</button>
<button u-on:click="$dispatch('picked', {id: {{ item.id }}})">Pick</button>
```

`$set` and `$dispatch` need no action in Rust. See [events](events.md) for `#[on]`.

## Inside an action

These work in an action, in the browser:

| | |
|---|---|
| `unscripted_ui::redirect(url)` | Sends the browser to `url`, with a full page load |
| `unscripted_ui::navigate(url)` | Goes to `url` without reloading, as `u-navigate` does. See [navigation](navigation.md) |
| `unscripted_ui::dispatch(name, payload)` | `$dispatch`, from Rust: `dispatch("saved", self.id)` |
| `unscripted_ui::dispatch_to::<C>(name, payload)` | To components of type `C` only |

The server's functions, such as `request()`, `changed()` and `validate()`, aren't in the browser
build: call them from a server function.

## Return types and errors

An action returns `()`, or `Result<(), E>` where `E` converts into a `ServerError` (a
`ServerError` itself, usually, so `?` passes a server function's error on). What happens next
depends on the error:

| The action returns | The page |
|---|---|
| `()` or `Ok(())` | Renders, and clears the field errors |
| An error with field errors (`ServerError::invalid`, a validation failure) | Renders with them: `error("field")` shows each field's first message |
| Another error, status 500 or above | Shows the message in a panel over the page, and in the console |
| Another error, below 500 (403, 404, an offline call's 0) | Logs it to the console only, clears the field errors, and renders |

The `updated` hook is different: when it succeeds, or fails without field errors, other fields'
errors stay (see [Forms](forms.md#showing-errors)).

```html
{% if error("draft") %}<p class="error">{{ error("draft") }}</p>{% endif %}
```

Things to know:

- **Field errors last until the next action,** or until the user changes that field: typing in
  a `u-model` input clears that field's messages only, and the `updated` hook doesn't clear the
  others.
- **Changes made before the error are kept.** An action that fails half way still renders what
  it changed; there's no rollback.
- **A 4xx without field errors is silent** apart from the console. To tell the user, match the
  error and put a message in state:

```rust
pub async fn save(&mut self) {
    match save_count(self.count).await {
        Ok(saved) => self.saved = saved,
        Err(error) if error.is_offline() => self.notice = Some("You're offline. Try again when you're back.".into()),
        Err(error) => self.notice = Some(error.message),
    }
}
```

See [server functions](server-functions.md#errors) for where errors come from.

## What can't be called

`u-on` calls only the component's own actions and the `$` actions above. It can't call private
methods, hooks, or `#[server]` functions directly: wrap a server call in an action. A name the
component doesn't have logs "there's no action called `...`" to the console.

A child component's elements call the child's actions, not the parent's; `$parent` reaches the
parent. See [nested components](nested-components.md).
