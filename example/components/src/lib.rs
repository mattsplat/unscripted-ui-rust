//! The example's components. This crate is compiled twice: to wasm, where the actions run, and
//! natively, where the `#[server]` functions run and the first page is rendered.

use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

unscripted_ui::start!(Counter, Chat, Stats);

// ---- Counter: actions in the browser, a server call, and a push -------------------------------

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
    pub saved: i64,
    heard: Option<i64>,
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

    /// Every page hears what any page saved.
    #[on(push = "counter")]
    pub fn heard(&mut self, value: i64) {
        self.heard = Some(value);
    }
}

#[server]
pub async fn save_count(count: i64) -> Result<i64, ServerError> {
    if count.abs() > 1000 {
        return Err(ServerError::new(422, "That's too far from zero to save."));
    }
    server::COUNT.store(count, std::sync::atomic::Ordering::Relaxed);
    unscripted_ui::publish("counter", count);
    Ok(count)
}

// ---- Chat: server validation, pushes by room, and offline ------------------------------------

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
            Ok(()) => {
                self.draft.clear();
                self.notice = None;
                unscripted_ui::dispatch("message-sent", ());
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

    /// Everyone in the room gets each message, this page included.
    #[on(push = "rooms.{room}")]
    pub fn received(&mut self, message: Message) {
        if !self.messages.iter().any(|m| m.id == message.id) {
            self.messages.push(message);
        }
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
pub async fn post(room: String, name: String, text: String) -> Result<(), ServerError> {
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err(ServerError::invalid("draft", "Say something first."));
    }
    if text.len() > 200 {
        return Err(ServerError::invalid("draft", "Keep it under 200 characters."));
    }
    let name = if name.trim().is_empty() { "Someone".to_owned() } else { name.trim().chars().take(20).collect() };
    let message = server::remember(&room, name, text);
    unscripted_ui::publish(format!("rooms.{room}"), message);
    Ok(())
}

// ---- Stats: hears another component's event --------------------------------------------------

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
}
