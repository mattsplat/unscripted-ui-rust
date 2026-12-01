//! A to-do list shared by every open tab. Run it from this directory, in two terminals:
//!
//! ```sh
//! cp .env.example .env && sed -i "" "s|^APP_KEY=|APP_KEY=base64:$(openssl rand -base64 32)|" .env
//! cargo run --example todos -- reverb:start   # the WebSocket server, on :6001
//! cargo run --example todos                   # the app, on :8000
//! ```

use std::process::ExitCode;
use std::sync::Mutex;

use laravel::http::Request;
use laravel::prelude::*;
use laravel::validation::Validate;
use laravel::view::View;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, Ui, actions};

#[derive(Serialize, Deserialize, Clone)]
pub struct Todo {
    id: u32,
    title: String,
    done: bool,
}

/// What the form takes. Validated on its own, since `Todos` holds records too.
#[derive(Serialize, Deserialize, Default, Validate)]
pub struct NewTodo {
    #[validate(required, max_length(40), label = "to-do")]
    pub title: String,
}

/// The list every tab shows. A real app would use its database.
static LIST: Mutex<(u32, Vec<Todo>)> = Mutex::new((0, Vec::new()));

fn list() -> Vec<Todo> {
    LIST.lock().unwrap().1.clone()
}

/// The list: the form, the filters, and a child `TodoItem` for each to-do.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.todos")]
pub struct Todos {
    pub form: NewTodo,
    pub search: String,
    pub show_done: bool,
    todos: Vec<Todo>,
    polls: u32,
}

#[actions]
impl Todos {
    pub async fn add(&mut self) -> laravel::Result<()> {
        unscripted_ui::validate(&self.form, "form").await?;
        // Pretend to be a slow database, so `u-loading` has something to show.
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        {
            let mut list = LIST.lock().unwrap();
            list.0 += 1;
            let id = list.0;
            list.1.push(Todo { id, title: std::mem::take(&mut self.form.title), done: false });
        }
        self.todos = list();
        changed().await
    }

    /// Empties the list and loads the page again.
    pub async fn start_over(&mut self) -> laravel::Result<()> {
        LIST.lock().unwrap().1.clear();
        changed().await?;
        unscripted_ui::redirect("/");
        Ok(())
    }

    /// A `TodoItem` on this page changed the list.
    #[on("todo-changed")]
    pub async fn item_changed(&mut self) {
        self.todos = list();
    }

    /// Another tab changed the list.
    #[on(public = "todos", event = "TodosChanged")]
    pub async fn reload(&mut self) {
        self.todos = list();
    }

    /// Called by `u-poll`, to show that it runs.
    pub async fn tick(&mut self) {
        self.polls += 1;
    }
}

/// One to-do, as a child of `Todos`. It keeps its own state, such as whether it's being edited,
/// while the list renders again around it.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.todo_item")]
pub struct TodoItem {
    id: u32,
    title: String,
    done: bool,
    editing: bool,
    pub draft: String,
}

#[actions]
impl TodoItem {
    pub async fn toggle(&mut self) -> laravel::Result<()> {
        self.save_with(|todo| todo.done = !todo.done).await
    }

    pub async fn edit(&mut self) {
        self.editing = true;
        self.draft = self.title.clone();
    }

    pub async fn cancel(&mut self) {
        self.editing = false;
    }

    pub async fn rename(&mut self) -> laravel::Result<()> {
        let title = self.draft.trim().to_owned();
        if title.is_empty() {
            laravel::validation::invalid!(draft => "A to-do needs a title.");
        }
        self.editing = false;
        self.save_with(|todo| todo.title = title).await
    }

    pub async fn remove(&mut self, request: &Request) -> laravel::Result<()> {
        tracing::info!(ip = %request.ip(), id = self.id, "Removing a to-do");
        LIST.lock().unwrap().1.retain(|todo| todo.id != self.id);
        unscripted_ui::dispatch("todo-changed", self.id);
        changed().await
    }

    /// Another tab changed the list: this to-do may have changed too.
    #[on(public = "todos", event = "TodosChanged")]
    pub async fn reload(&mut self) {
        if let Some(todo) = list().into_iter().find(|todo| todo.id == self.id) {
            self.title = todo.title;
            self.done = todo.done;
        }
    }
}

impl TodoItem {
    async fn save_with(&mut self, change: impl FnOnce(&mut Todo)) -> laravel::Result<()> {
        if let Some(todo) = LIST.lock().unwrap().1.iter_mut().find(|todo| todo.id == self.id) {
            change(todo);
            self.title = todo.title.clone();
            self.done = todo.done;
        }
        unscripted_ui::dispatch("todo-changed", self.id);
        changed().await
    }
}

/// Tells the other tabs the list changed: `to_others` leaves out this one, which `ui.js`
/// identifies with Echo's socket id. `send_now` skips the queue, so this example needs no queue
/// worker.
async fn changed() -> laravel::Result<()> {
    laravel::broadcast::public("todos").send_now("TodosChanged", serde_json::json!({})).to_others().await
}

impl Todos {
    fn new() -> Self {
        Self { todos: list(), show_done: true, ..Default::default() }
    }
}

// ---- The lab: one full-page component that tries every feature ----------------------------------

const FRUIT: [&str; 6] = ["apple", "apricot", "banana", "cherry", "grape", "mango"];

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.lab", layout = "layouts.app")]
pub struct Lab {
    greeting: String,
    #[url]
    pub q: String,
    results: Vec<String>,
    pub note: String,
    saved_note: String,
    items: Vec<u32>,
    escapes: u32,
    onces: u32,
    pub count: u32,
    menu_open: bool,
    answer: String,
    pub photo: Option<unscripted_ui::Upload>,
    stored: String,
}

#[actions]
impl Lab {
    pub async fn mount(&mut self) {
        self.items = vec![1, 2, 3];
        self.search();
    }

    /// Runs after `u-model` changes a field.
    async fn updated(&mut self, field: &str) {
        if field == "q" {
            self.search();
        }
    }

    pub async fn greet(&mut self) {
        self.greeting = "Hello from u-init".into();
    }

    pub async fn save_note(&mut self) {
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        self.saved_note = self.note.clone();
    }

    pub async fn add_item(&mut self) {
        let next = self.items.iter().max().copied().unwrap_or(0) + 1;
        self.items.push(next);
    }

    pub async fn remove_item(&mut self, item: u32) {
        self.items.retain(|other| *other != item);
    }

    pub async fn escaped(&mut self) {
        self.escapes += 1;
    }

    pub async fn once(&mut self) {
        self.onces += 1;
    }

    pub async fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
    }

    pub async fn bump(&mut self) {
        self.count += 1;
    }

    #[stream]
    pub async fn ask(&mut self) {
        self.answer.clear();
        for word in ["Streaming ", "one ", "word ", "at ", "a ", "time."] {
            unscripted_ui::stream("answer", word);
            self.answer.push_str(word);
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    }

    pub async fn save_photo(&mut self) -> laravel::Result<()> {
        if let Some(photo) = self.photo.take() {
            self.stored = format!("{} ({} bytes) at {}", photo.name(), photo.size(), photo.store("photos").await?);
        }
        Ok(())
    }

    pub async fn explode(&mut self) -> laravel::Result<()> {
        Err(laravel::abort_with(500, "This action fails on purpose."))
    }
}

impl Lab {
    fn search(&mut self) {
        self.results = FRUIT.iter().filter(|fruit| fruit.contains(self.q.as_str())).map(|f| (*f).to_owned()).collect();
    }
}

/// A child whose `count` follows its parent's (`#[reactive]`), while `label` stays its own.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.badge")]
pub struct Badge {
    #[reactive]
    count: u32,
    label: String,
}

#[actions]
impl Badge {
    pub async fn relabel(&mut self) {
        self.label = "relabelled".into();
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.stats")]
pub struct Stats {
    total: usize,
}

#[actions]
impl Stats {
    /// Slow on purpose: lazy loading is for components like this.
    pub async fn mount(&mut self) {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        self.total = FRUIT.len();
    }
}

async fn home() -> laravel::Result<View> {
    Ok(view("home", ()).with_html("todos", unscripted_ui::render(&Todos::new())?))
}

fn main() -> ExitCode {
    {
        let mut list = LIST.lock().unwrap();
        for (i, title) in ["Milk", "Eggs", "Bread"].into_iter().enumerate() {
            list.1.push(Todo { id: i as u32 + 1, title: title.into(), done: i == 2 });
        }
        list.0 = 3;
    }

    Application::configure()
        .with_providers(|providers| {
            providers.add(
                Ui::new()
                    .component::<Todos>()
                    .component::<TodoItem>()
                    .component::<Lab>()
                    .component::<Badge>()
                    .component::<Stats>(),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", home);
                route.get("/lab", unscripted_ui::page::<Lab>);
            });
        })
        .run()
}
