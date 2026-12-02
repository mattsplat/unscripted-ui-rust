# Nested components

A template can hold other components with `component(...)`. Each child is a component of its
own, with its own state and actions, and keeps its state when the parent renders again.

```html
<!-- templates/todos.html -->
<ul>
    {% for todo in todos %}
        {{ component("todo_item", {"todo": todo}, key=todo.id) }}
    {% endfor %}
</ul>
```

```rust
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Todo {
    pub id: u64,
    pub title: String,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/todo_item.html")]
pub struct TodoItem {
    pub todo: Todo,
    editing: bool,
}

#[actions]
impl TodoItem {
    pub fn edit(&mut self) {
        self.editing = true;
    }
}
```

```html
<!-- templates/todo_item.html -->
<li>
    {% if editing %}<input value="{{ todo.title }}">{% else %}{{ todo.title }}{% endif %}
    <button u-on:click="edit">Edit</button>
</li>
```

A component's name is its struct's name in snake case (`TodoItem` is `todo_item`), unless
`#[component(name = "...")]` gives another. Every component a page can hold, children included,
goes in `unscripted_ui::start!`.

## Props

`component("name", props)` takes a map of fields. The child starts from its `Default`, with the
props over it. From then on its state is its own: the parent rendering again with different
props doesn't change it, except for `#[reactive]` fields. Its other fields (`editing` above) are
never touched by the parent.

## Reactive props

```rust
pub struct TodoItem {
    #[reactive]
    pub todo: Todo,
    editing: bool,
}
```

A `#[reactive]` field follows the parent. Each time the parent renders, a child whose reactive
field differs from the prop takes the new value and renders. The `updated` hook doesn't run for
it. A change the child makes to a reactive field of its own is put back the next time the parent
renders.

## Keys

`key=` tells children apart, so each keeps its state as a list is reordered, added to or
shortened. Use something stable, such as the row's id. A child without a key is numbered by its
place among the children that render renders, so unkeyed children in a list that changes order
take each other's state.

- **The server and the browser match children the same way.** The server marks each child's
  root element with its key, and when the WebAssembly starts, each child is found by it and
  keeps the state the server rendered. Unkeyed children match because both sides number them
  in the same order, from the same template and state.
- Two children of one component with the same key are an error in the browser: the parent
  doesn't render, and the console says which key. The server doesn't check, so this shows up
  only once the page is running.
- A child the parent stops rendering is dropped, with its state and its own children. Rendering
  it again starts it afresh, from its `Default` and the props.

## Talking to the parent

Clicks and typing inside a child go to the child: a parent's `u-on` on an element around a child
doesn't hear what happens inside it.

In the child's template, `$parent` calls the parent's action:

```html
<button u-on:click="$parent.remove({{ todo.id }})">Remove</button>
```

The parent runs it as if its own button had, so the parent's `u-loading="remove"` shows.

From an action, dispatch an [event](events.md) to the parent's type, and listen for it there:

```rust
// in the child
pub fn done(&mut self) {
    unscripted_ui::dispatch_to::<Todos>("todo-done", self.todo.id);
}
```

```rust
// in the parent
#[on("todo-done")]
pub async fn complete(&mut self, id: u64) -> Result<(), ServerError> {
    self.todos = complete_todo(id).await?;
    Ok(())
}
```

The other way, a parent reaches its children through props, or with
`dispatch_to::<TodoItem>(...)`. That reaches every `TodoItem` on the page, so put an id in the
payload and let each child check it.

## Lazy children

```html
{{ component("weather", {"city": city}, lazy=true, placeholder="Loading weather…") }}
```

A lazy child renders as its placeholder (text, or HTML marked `|safe`). Once that's on screen, the browser asks the server
to mount the child (its `Default`, the props, then its [`mount` hook](lifecycle-hooks.md#mount)),
then starts it with the state that comes back. It suits slow components, and ones far down the
page.

- It needs the server: offline, the placeholder stays, and the console says why.
- It must be in HTML the server rendered: the server mounts only what it rendered a placeholder
  for. See [Server rendering](server-rendering.md#lazy-components).
- A child without `lazy=true` never runs `mount`, on the server or in the browser: a template
  can't wait.

## On the server

On the first page load, children are rendered with their parent, each from its `Default` and
the props. `component(...)` works in your page views too, for components that aren't anyone's
child. See [Server rendering](server-rendering.md).

## Macros instead

For markup with no state of its own, a MiniJinja macro in the same template is lighter: it's
part of the parent, with no component of its own.

```html
{% macro badge(text) %}<span class="badge">{{ text }}</span>{% endmacro %}
<p>{{ badge("new") }}</p>
```
