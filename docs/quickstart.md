# Quickstart

Build a counter, then a todo list saved on the server. You'll make a new app from scratch: a
components crate, a Laravel for Rust app that serves it, and the WebAssembly build that runs the
components in the browser. You need Rust 1.99 or newer; [installation](installation.md) has the
details behind each step.

## 1. The crates

Your components live in their own crate, compiled twice: to WebAssembly for the browser, and
natively into the app. Make this layout:

```
quickstart/
├── Cargo.toml
├── components/
│   ├── Cargo.toml
│   ├── src/lib.rs
│   └── templates/
│       ├── counter.html
│       └── todos.html
└── app/
    ├── Cargo.toml
    ├── .env
    ├── src/main.rs
    ├── public/
    └── resources/views/layouts/app.html
```

`Cargo.toml`, the workspace:

```toml
[workspace]
members = ["components", "app"]
resolver = "3"

# Keeps the .wasm small.
[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
panic = "abort"
strip = true
```

`components/Cargo.toml`:

```toml
[package]
name = "components"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
serde = { version = "1", features = ["derive"] }
```

`app/Cargo.toml`:

```toml
[package]
name = "app"
version = "0.1.0"
edition = "2024"

[dependencies]
components = { path = "../components" }
unscripted-ui = { git = "https://github.com/mattsplat/unscripted-ui-rust" }
laravel-rust = { version = "0.1.3", default-features = false, features = ["minijinja"] }
```

Add the browser target once:

```sh
rustup target add wasm32-wasip1
```

## 2. A counter

`components/src/lib.rs`:

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, actions};

unscripted_ui::start!(Counter);

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
}

#[actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }

    pub fn decrement(&mut self) {
        self.count -= 1;
    }
}
```

`components/templates/counter.html`:

```html
<div>
    <button u-on:click="decrement">−</button>
    <span>{{ count }}</span>
    <button u-on:click="increment">+</button>
</div>
```

A component is a struct (its state), a template, and an `#[actions]` block (the methods the page
calls). The template is [MiniJinja](https://docs.rs/minijinja), and sees the struct's fields as
variables. `u-on:click="increment"` calls `increment` when the button is clicked, and the
component renders again. `start!` lists the components the browser build knows.

## 3. The app

`app/src/main.rs`:

```rust
use std::process::ExitCode;

use components::Counter;
use laravel::prelude::*;

fn main() -> ExitCode {
    Application::configure()
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/counter", unscripted_ui::page::<Counter>);
            });
        })
        .run()
}
```

`unscripted_ui::page::<Counter>` is a route handler that renders the component as the whole
page, inside the layout `layouts.app`. Create it, `app/resources/views/layouts/app.html`:

```html
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <title>Quickstart</title>
</head>
<body>
    {{ slot }}
    {{ unscripted_scripts("/app.wasm") }}
</body>
</html>
```

`{{ slot }}` is where the component goes. `unscripted_scripts("/app.wasm")` loads `ui.js`, your
components' WebAssembly, and the runtime that starts it.

The app needs a key for its sessions. From the workspace folder, create `app/.env`:

```sh
printf 'APP_NAME=Quickstart\nAPP_DEBUG=true\nAPP_KEY=base64:%s\n' "$(openssl rand -base64 32)" > app/.env
```

## 4. Build and run

Build the components for the browser, into the app's `public/` folder, which the app serves:

```sh
cargo build --release --target wasm32-wasip1 -p components
cp target/wasm32-wasip1/release/components.wasm app/public/app.wasm
```

Then start the app, from its own folder:

```sh
cd app
cargo run
```

Open `http://127.0.0.1:8000/counter` and click. (Port 8000 taken? Run
`SERVER_PORT=8001 cargo run`.) The count changes with no request to your
server: the component is running in the browser. Open the network tab to check. The first HTML
came from the server, which compiled the same crate and rendered the same template.

**After changing a component or a template, rebuild both:** run the two build commands again,
and restart `cargo run`. Templates are compiled into both builds, so neither picks up an edit on
its own.

## 5. A todo list

Todos are kept on the server, so this component needs it. Change `components/src/lib.rs` to
this, keeping `Counter` as it was. Note the new imports, and `Todos` in `start!`:

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

unscripted_ui::start!(Counter, Todos);

// ... Counter as before ...

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Todo {
    pub id: u64,
    pub title: String,
    pub done: bool,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/todos.html")]
pub struct Todos {
    pub draft: String,
    pub todos: Vec<Todo>,
}

#[actions]
impl Todos {
    /// Runs on the server, before the first render.
    async fn mount(&mut self) -> Result<(), ServerError> {
        self.todos = list_todos().await?;
        Ok(())
    }

    /// Runs in the browser, and waits for the server.
    pub async fn add(&mut self) -> Result<(), ServerError> {
        self.todos = add_todo(self.draft.clone()).await?;
        self.draft.clear();
        Ok(())
    }

    pub async fn toggle(&mut self, id: u64) -> Result<(), ServerError> {
        self.todos = toggle_todo(id).await?;
        Ok(())
    }
}

#[server]
pub async fn list_todos() -> Result<Vec<Todo>, ServerError> {
    Ok(store::all())
}

#[server]
pub async fn add_todo(title: String) -> Result<Vec<Todo>, ServerError> {
    let title = title.trim().to_owned();
    if title.is_empty() {
        return Err(ServerError::invalid("draft", "Say what needs doing."));
    }
    if title.chars().count() > 100 {
        return Err(ServerError::invalid("draft", "Keep it under 100 characters."));
    }
    store::add(title);
    Ok(store::all())
}

#[server]
pub async fn toggle_todo(id: u64) -> Result<Vec<Todo>, ServerError> {
    store::toggle(id);
    Ok(store::all())
}

/// The server's copy of the todos, in memory. The browser build never sees this.
#[cfg(not(target_arch = "wasm32"))]
mod store {
    use std::sync::Mutex;

    use super::Todo;

    static TODOS: Mutex<Vec<Todo>> = Mutex::new(Vec::new());

    pub fn all() -> Vec<Todo> {
        TODOS.lock().unwrap().clone()
    }

    pub fn add(title: String) {
        let mut todos = TODOS.lock().unwrap();
        let id = todos.len() as u64 + 1;
        todos.push(Todo { id, title, done: false });
    }

    pub fn toggle(id: u64) {
        if let Some(todo) = TODOS.lock().unwrap().iter_mut().find(|todo| todo.id == id) {
            todo.done = !todo.done;
        }
    }
}
```

`components/templates/todos.html`:

```html
<section>
    <form u-on:submit.prevent="add">
        <input u-model="draft" placeholder="What needs doing?" autocomplete="off">
        <button>Add</button>
        <span u-loading="add">Saving…</span>
    </form>
    {% if error("draft") %}<p class="error">{{ error("draft") }}</p>{% endif %}

    <ul>
        {% for todo in todos %}
            <li u-key="{{ todo.id }}">
                <label>
                    <input type="checkbox" {% if todo.done %}checked{% endif %} u-on:change="toggle({{ todo.id }})">
                    {{ todo.title }}
                </label>
            </li>
        {% else %}
            <li>Nothing yet.</li>
        {% endfor %}
    </ul>
</section>
```

Add a route beside the counter's, and import `Todos`:

```rust
use components::{Counter, Todos};

// in with_routing:
route.get("/todos", unscripted_ui::page::<Todos>);
```

Rebuild both, restart, and open `/todos`. Open it in a second tab too: what you add in one is
there when the other reloads (see [live updates](live-updates.md) to show it at once).

What's happening:

- **`#[server]` functions run on the server.** In the browser build, each one's body is
  replaced by a call to the server with the same signature, so `add_todo(...).await` sends a
  request and waits for the answer. The `store` module is compiled only for the server, under
  `#[cfg(not(target_arch = "wasm32"))]`, so it never reaches the browser.
- **`add` runs in the browser.** It sends the draft to `add_todo`, and if that fails, `?` returns
  the error, so the draft stays where it was.
- **`ServerError::invalid("draft", ...)`** is a validation failure for the field `draft`, and
  `error("draft")` shows its message. The next action that succeeds clears it.
- **`mount` runs on the server** before the first render, so the page arrives with the list. It
  isn't compiled into the browser build at all.
- **`u-model="draft"`** sets the `draft` field as you type. **`u-on:submit.prevent`** calls `add`
  without the browser submitting the form, and the form is locked while `add` waits.
- **`toggle({{ todo.id }})`** passes an argument from the template. Arguments are JSON.
- **`u-loading="add"`** is shown only while `add` runs. **`u-key`** keeps each row's element as
  rows come and go.
- **Every `#[server]` function is an endpoint.** Anyone can call `add_todo` with any title, so it
  checks the title itself. See [security](security.md).

## Next

- [Coming from Livewire](coming-from-livewire.md), if you know it.
- [Server functions](server-functions.md), for errors, the request and validation.
- [Live updates](live-updates.md), to show other people's todos as they're added.
