//! Components for Laravel for Rust that run in the browser.
//!
//! A component is a struct, a Jinja template and its actions, in a crate that's compiled twice:
//! to WebAssembly for the browser, where its actions run, offline too, and for the server, which
//! renders the first page and runs its `#[server]` functions. The page and the server talk over
//! one two-way socket: the browser calls server functions on it, and the server pushes to pages
//! on it whenever it likes.
//!
//! ```ignore
//! use serde::{Deserialize, Serialize};
//! use unscripted_ui::{Component, ServerError, actions, server};
//!
//! #[derive(Serialize, Deserialize, Default, Component)]
//! #[component(template = "templates/counter.html")]
//! pub struct Counter {
//!     pub count: i64,
//!     saved: Option<i64>,
//! }
//!
//! #[actions]
//! impl Counter {
//!     /// Runs in the browser: no request, and it works offline.
//!     pub fn increment(&mut self) {
//!         self.count += 1;
//!     }
//!
//!     /// Runs in the browser, and waits for the server.
//!     pub async fn save(&mut self) -> Result<(), ServerError> {
//!         self.saved = Some(save_count(self.count).await?);
//!         Ok(())
//!     }
//! }
//!
//! /// Runs on the server; the browser build calls it over the socket.
//! #[server]
//! pub async fn save_count(count: i64) -> Result<i64, ServerError> {
//!     unscripted_ui::publish("counter", count);
//!     Ok(count)
//! }
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub use unscripted_ui_macros::{Component, actions, server};

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod server;

#[cfg(target_arch = "wasm32")]
pub use browser::dispatch;
#[cfg(not(target_arch = "wasm32"))]
pub use server::{Ui, dispatch, publish, render, request};

#[doc(hidden)]
pub mod __private {
    pub use serde_json::Value as Json;

    #[cfg(target_arch = "wasm32")]
    pub use crate::browser::{LocalFuture, call};
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::server::{ServerFn, answer};
    #[cfg(not(target_arch = "wasm32"))]
    pub use inventory;
    #[cfg(target_arch = "wasm32")]
    pub use unscripted;

    pub fn to_json<T: serde::Serialize>(value: &T) -> Json {
        serde_json::to_value(value).unwrap_or(Json::Null)
    }
}

/// The browser's entry point, in your components crate's `lib.rs`: the components its pages
/// may hold. It does nothing in the server build.
///
/// ```ignore
/// unscripted_ui::start!(Counter, Chat);
/// ```
#[macro_export]
macro_rules! start {
    ($($component:ty),* $(,)?) => {
        #[cfg(target_arch = "wasm32")]
        $crate::__private::unscripted::main!(__unscripted_ui_start);

        #[cfg(target_arch = "wasm32")]
        fn __unscripted_ui_start() {
            $crate::browser::start(::std::vec![$($crate::browser::kind::<$component>()),*]);
        }
    };
}

/// A struct the page shows and the browser runs. Derive it with `#[derive(Component)]` and
/// `#[component(template = "...")]`.
pub trait Component: Actions + Serialize + DeserializeOwned + Default + 'static {
    /// Its name on the page, in `u-component`.
    const NAME: &'static str;
    /// Its template, compiled in.
    const TEMPLATE: &'static str;
}

/// A component's actions. Implement it with `#[actions]` on the component's `impl` block.
pub trait Actions: Sized {
    /// What the component listens for: its actions' `#[on(...)]` attributes.
    const LISTENERS: &'static [Listener] = &[];

    #[cfg(target_arch = "wasm32")]
    #[doc(hidden)]
    fn __dispatch(
        this: std::rc::Rc<RefCell<Self>>,
        method: String,
        args: Vec<Json>,
    ) -> __private::LocalFuture<Result<(), ServerError>>;
}

/// An action's `#[on("saved")]` or `#[on(push = "rooms.{room_id}")]`.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// `event` for an event a component dispatches; `push` for what the server publishes.
    pub kind: &'static str,
    /// The event's name, or the topic, with `{field}`s from the component's state.
    pub topic: &'static str,
    /// The action to call.
    pub method: &'static str,
}

/// Why a server function, or an action, failed: an HTTP-style status, a message, and
/// validation errors by field, which the component's template shows with `error("field")`.
///
/// A status of 0 means the server couldn't be reached: the page is offline.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServerError {
    pub status: u16,
    pub message: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub errors: BTreeMap<String, Vec<String>>,
}

impl ServerError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), errors: BTreeMap::new() }
    }

    /// A validation failure: a `422` with one message for a field.
    pub fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        let mut errors = BTreeMap::new();
        errors.insert(field.into(), vec![message.clone()]);
        Self { status: 422, message, errors }
    }

    /// Whether the server couldn't be reached.
    pub fn is_offline(&self) -> bool {
        self.status == 0
    }

    #[doc(hidden)]
    pub fn no_action(method: &str) -> Self {
        Self::new(404, format!("there's no action called `{method}`"))
    }
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.status == 0 { write!(f, "offline: {}", self.message) } else { write!(f, "{} ({})", self.message, self.status) }
    }
}

impl std::error::Error for ServerError {}

/// What an action may return: nothing, or a `Result` whose error is a [`ServerError`].
pub trait ActionResult {
    #[doc(hidden)]
    fn __into(self) -> Result<(), ServerError>;
}

impl ActionResult for () {
    fn __into(self) -> Result<(), ServerError> {
        Ok(())
    }
}

impl<E: Into<ServerError>> ActionResult for Result<(), E> {
    fn __into(self) -> Result<(), ServerError> {
        self.map_err(Into::into)
    }
}

/// Reads an argument from the page's JSON. A missing one is `null`, so an `Option` may be left out.
#[doc(hidden)]
pub fn __arg<T: DeserializeOwned>(function: &str, position: usize, value: Json) -> Result<T, ServerError> {
    serde_json::from_value(value)
        .map_err(|error| ServerError::new(422, format!("argument {} of `{function}` doesn't fit: {error}", position + 1)))
}

// ---- Templates: the same rendering in both builds --------------------------------------------------

thread_local! {
    static TEMPLATES: RefCell<minijinja::Environment<'static>> = RefCell::new(environment());
}

fn environment() -> minijinja::Environment<'static> {
    let mut env = minijinja::Environment::new();
    // Templates are registered by component name, which has no `.html` for MiniJinja to go by:
    // escape every value, as Laravel's views do.
    env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
    // `error("field")`: the field's first validation message, from the last failed action.
    env.add_function("error", |state: &minijinja::State, field: String| -> Option<String> {
        let errors = state.lookup("errors")?;
        let messages = errors.get_attr(&field).ok()?;
        messages.get_item_by_index(0).ok().filter(|m| !m.is_undefined()).map(|m| m.to_string())
    });
    env
}

/// Renders a component's template with its state, and `errors` for `error("field")`.
pub(crate) fn render_template<C: Component>(component: &C, errors: &BTreeMap<String, Vec<String>>) -> Result<String, String> {
    let mut context = serde_json::to_value(component).map_err(|e| format!("{} can't be serialized: {e}", C::NAME))?;
    if let Json::Object(map) = &mut context {
        map.insert("errors".into(), serde_json::to_value(errors).unwrap_or_default());
    }
    TEMPLATES.with(|templates| {
        if templates.borrow().get_template(C::NAME).is_err() {
            templates.borrow_mut().add_template(C::NAME, C::TEMPLATE).map_err(|e| format!("{}'s template: {e}", C::NAME))?;
        }
        let templates = templates.borrow();
        let template = templates.get_template(C::NAME).map_err(|e| e.to_string())?;
        template.render(context).map_err(|e| format!("{}'s template: {e:#}", C::NAME))
    })
}

/// Puts `attributes` in the first element tag of `html`.
pub(crate) fn with_root_attributes(html: &str, attributes: &str) -> Option<String> {
    let mut search = 0;
    while let Some(offset) = html[search..].find('<') {
        let start = search + offset;
        let rest = &html[start + 1..];
        if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let name_end = rest.find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')?;
            let at = start + 1 + name_end;
            return Some(format!("{}{attributes}{}", &html[..at], &html[at..]));
        }
        search = start + 1;
    }
    None
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// A listener's topic, with each `{field}` filled from the component's state.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn topic(pattern: &str, state: &Json) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|close| open + close) else { break };
        let value = rest[open + 1..close].split('.').try_fold(state, |value, key| value.get(key));
        out.push_str(&rest[..open]);
        match value {
            Some(Json::String(text)) => out.push_str(text),
            Some(other) => out.push_str(&other.to_string()),
            None => {}
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_fill_fields_from_the_state() {
        let state = serde_json::json!({ "room": { "id": 42 }, "name": "general" });
        assert_eq!(topic("rooms.{room.id}", &state), "rooms.42");
        assert_eq!(topic("chat.{name}.typing", &state), "chat.general.typing");
        assert_eq!(topic("plain", &state), "plain");
    }

    #[test]
    fn root_attributes_go_in_the_first_element() {
        assert_eq!(with_root_attributes("\n<div class=\"a\">x</div>", " u-x").unwrap(), "\n<div u-x class=\"a\">x</div>");
        assert!(with_root_attributes("text", " u-x").is_none());
    }
}
