//! The example's components. This crate is compiled twice: to wasm, where the actions run, and
//! natively, where the `#[server]` functions and `mount` hooks run and the first page is rendered.

use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, Upload, actions, server};

unscripted_ui::start!(Counter, Chat, Stats, Lab, Badge, Weather, Probe, Ticker, Tally);

// ---- Counter: browser actions, a server call, `changed` and `publish` ------------------------

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
    pub saved: i64,
    live: Option<i64>,
    problem: Option<String>,
}

#[actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }

    pub fn decrement(&mut self) {
        self.count -= 1;
    }

    pub async fn save(&mut self) {
        match save_count(self.count).await {
            Ok(saved) => {
                self.saved = saved;
                self.problem = None;
            }
            Err(error) if error.is_offline() => self.problem = Some("You're offline: + and − still work, save when you're back.".into()),
            Err(error) => self.problem = Some(error.message),
        }
    }

    /// Another page saved: fetch the saved count. Works over polling and the socket.
    #[on(changed = "counter")]
    pub async fn reload(&mut self) -> Result<(), ServerError> {
        self.saved = saved_count().await?;
        Ok(())
    }

    /// The value itself, pushed: only with the socket.
    #[on(push = "counter.live")]
    pub fn heard(&mut self, value: i64) {
        self.live = Some(value);
    }
}

#[server]
pub async fn save_count(count: i64) -> Result<i64, ServerError> {
    if count.abs() > 1000 {
        return Err(ServerError::new(422, "That's too far from zero to save."));
    }
    server::COUNT.store(count, std::sync::atomic::Ordering::Relaxed);
    unscripted_ui::changed_to_others("counter");
    unscripted_ui::publish_to_others("counter.live", count);
    Ok(count)
}

#[server]
pub async fn saved_count() -> Result<i64, ServerError> {
    Ok(server::COUNT.load(std::sync::atomic::Ordering::Relaxed))
}

// ---- Chat: validation, `changed` by room, offline, and a child that hears its event -----------

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Message {
    pub id: u64,
    pub name: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/chat.html")]
pub struct Chat {
    pub room: String,
    pub name: String,
    pub draft: String,
    pub messages: Vec<Message>,
    notice: Option<String>,
}

#[actions]
impl Chat {
    pub async fn send(&mut self) -> Result<(), ServerError> {
        match post(self.room.clone(), self.name.clone(), self.draft.clone()).await {
            Ok(messages) => {
                self.messages = messages;
                self.draft.clear();
                self.notice = None;
                unscripted_ui::dispatch_to::<Stats>("message-sent", ());
                Ok(())
            }
            // Offline, the draft stays where it is: send it again when the page is back.
            Err(error) if error.is_offline() => {
                self.notice = Some("Offline: your message is still in the box. Send it when you're back.".into());
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    #[on(changed = "rooms.{room}")]
    pub async fn reload(&mut self) -> Result<(), ServerError> {
        self.messages = history(self.room.clone()).await?;
        Ok(())
    }

    #[on("offline")]
    pub fn offline(&mut self) {
        self.notice = Some("Offline. You can keep typing.".into());
    }

    #[on("online")]
    pub fn online(&mut self) {
        self.notice = Some("Back online.".into());
    }
}

#[server]
pub async fn post(room: String, name: String, text: String) -> Result<Vec<Message>, ServerError> {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err(ServerError::invalid("draft", "Say something first."));
    }
    if text.len() > 200 {
        return Err(ServerError::invalid("draft", "Keep it under 200 characters."));
    }
    let name = if name.trim().is_empty() { "Someone".to_owned() } else { name.trim().chars().take(20).collect() };
    server::remember(&room, name, text);
    unscripted_ui::changed_to_others(format!("rooms.{room}"));
    Ok(server::history(&room))
}

#[server]
pub async fn history(room: String) -> Result<Vec<Message>, ServerError> {
    Ok(server::history(&room))
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/stats.html")]
pub struct Stats {
    sent: u32,
}

#[actions]
impl Stats {
    #[on("message-sent")]
    pub fn counted(&mut self) {
        self.sent += 1;
    }
}

// ---- Lab: a full page with every other feature ------------------------------------------------

const FRUIT: [&str; 6] = ["apple", "apricot", "banana", "cherry", "grape", "mango"];

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/lab.html", layout = "layouts.app")]
pub struct Lab {
    #[url]
    pub q: String,
    results: Vec<String>,
    count: u32,
    pub note: String,
    saved_note: String,
    answer: String,
    pub photo: Option<Upload>,
    stored: Option<String>,
}

#[actions]
impl Lab {
    /// On the server, before the first render: `q` has come from the address bar.
    async fn mount(&mut self) {
        self.search();
    }

    /// In the browser, after `u-model` changes a field.
    fn updated(&mut self, field: &str) {
        if field == "q" {
            self.search();
        }
    }

    pub fn bump(&mut self) {
        self.count += 1;
    }

    pub async fn save_slowly(&mut self) -> Result<(), ServerError> {
        self.saved_note = slow_echo(self.note.clone()).await?;
        Ok(())
    }

    pub async fn ask(&mut self) -> Result<(), ServerError> {
        self.answer = answer().await?;
        Ok(())
    }

    pub async fn keep(&mut self) -> Result<(), ServerError> {
        if let Some(photo) = self.photo.take() {
            self.stored = Some(keep_upload(photo).await?);
        }
        Ok(())
    }

    pub fn go_home(&mut self) {
        unscripted_ui::redirect("/");
    }

    pub async fn explode(&mut self) -> Result<(), ServerError> {
        fail().await
    }

    pub fn poke(&mut self) {
        unscripted_ui::dispatch_to::<Badge>("poke", ());
    }
}

impl Lab {
    fn search(&mut self) {
        self.results = FRUIT.iter().filter(|f| f.contains(self.q.as_str())).map(|f| (*f).to_owned()).collect();
    }
}

#[server]
pub async fn slow_echo(note: String) -> Result<String, ServerError> {
    tokio_sleep(700).await;
    Ok(note)
}

#[server]
pub async fn answer() -> Result<String, ServerError> {
    let mut whole = String::new();
    for word in ["Streaming ", "one ", "word ", "at ", "a ", "time."] {
        unscripted_ui::stream("answer", word);
        whole.push_str(word);
        tokio_sleep(150).await;
    }
    Ok(whole)
}

#[server]
pub async fn keep_upload(photo: Upload) -> Result<String, ServerError> {
    let size = photo.verified_size()?;
    let path = photo.store("photos").await?;
    Ok(format!("{path} ({size} bytes)"))
}

#[server]
pub async fn fail() -> Result<(), ServerError> {
    Err(ServerError::new(500, "This fails on purpose."))
}

#[cfg(not(target_arch = "wasm32"))]
async fn tokio_sleep(ms: u64) {
    server::sleep(ms).await;
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/badge.html")]
pub struct Badge {
    #[reactive]
    count: u32,
    label: String,
    pokes: u32,
}

#[actions]
impl Badge {
    pub fn relabel(&mut self) {
        self.label = "relabelled".into();
    }

    #[on("poke")]
    pub fn poked(&mut self) {
        self.pokes += 1;
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/weather.html")]
pub struct Weather {
    city: String,
    forecast: String,
}

#[actions]
impl Weather {
    /// Slow on purpose, on the server: lazy loading is for components like this.
    async fn mount(&mut self) {
        server::sleep(400).await;
        self.forecast = format!("sunny, {} letters of sunshine", self.city.len());
    }
}

// ---- Probe: the page-side behaviours, one per card (`/probe` and `/probe/two`) ---------------

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/probe.html", layout = "layouts.probe")]
pub struct Probe {
    clicks: u32,
    pub text: String,
    pub amount: Option<f64>,
    pub agree: bool,
    pub size: String,
    pub color: String,
    saved: String,
    pub query: String,
    searched: u32,
    crunched: u32,
    /// Shows a lazy child the server never rendered.
    pub weather: bool,
}

#[actions]
impl Probe {
    /// After `u-model` sets `query`: slow work in the browser, for `u-loading="query"`.
    fn updated(&mut self, field: &str) {
        if field == "query" {
            busy_work(400);
            self.searched += 1;
        }
    }

    pub fn click(&mut self) {
        self.clicks += 1;
    }

    pub async fn save_slowly(&mut self) -> Result<(), ServerError> {
        self.saved = slow_echo(format!("{} {} {}", self.agree, self.size, self.color)).await?;
        Ok(())
    }

    /// Slow work in the browser, for `u-loading="crunch"`.
    pub fn crunch(&mut self) {
        busy_work(600);
        self.crunched += 1;
    }

    /// As another tab's edit would arrive: the text changes under the caret.
    #[on("probe:edit")]
    pub fn edited(&mut self, text: String) {
        self.text = text;
    }
}

/// Keeps the browser's thread busy for about `ms` milliseconds.
fn busy_work(ms: u64) {
    let mut x = 0u64;
    for i in 0..ms * 1_000_000 {
        x = std::hint::black_box(x.wrapping_add(i));
    }
    std::hint::black_box(x);
}

/// A lazy child whose root is a `<p>`, with `u-init`, `u-poll` and a `.window` handler.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/ticker.html")]
pub struct Ticker {
    inits: u32,
    ticks: u32,
    keys: u32,
}

#[actions]
impl Ticker {
    pub fn started(&mut self) {
        self.inits += 1;
    }

    pub fn tick(&mut self) {
        self.ticks += 1;
    }

    pub fn key(&mut self) {
        self.keys += 1;
    }
}

/// In the probe layout, inside a `u-persist` element: it should keep working across pages.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/tally.html")]
pub struct Tally {
    count: u32,
}

#[actions]
impl Tally {
    pub fn bump(&mut self) {
        self.count += 1;
    }
}

/// What the server keeps. The browser build never sees this.
#[cfg(not(target_arch = "wasm32"))]
pub mod server {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
    use std::sync::{LazyLock, Mutex};

    use super::Message;

    pub static COUNT: AtomicI64 = AtomicI64::new(0);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static ROOMS: LazyLock<Mutex<HashMap<String, Vec<Message>>>> = LazyLock::new(Default::default);

    pub fn remember(room: &str, name: String, text: String) -> Message {
        let message = Message { id: NEXT.fetch_add(1, Ordering::Relaxed), name, text };
        ROOMS.lock().unwrap().entry(room.to_owned()).or_default().push(message.clone());
        message
    }

    pub fn history(room: &str) -> Vec<Message> {
        ROOMS.lock().unwrap().get(room).cloned().unwrap_or_default()
    }

    pub async fn sleep(ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }
}
