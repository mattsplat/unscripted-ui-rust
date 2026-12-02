//! Components for Laravel for Rust that run in the browser.
//!
//! A component is a struct, a Jinja template and its actions, in a crate that's compiled twice:
//! to WebAssembly for the browser, where its actions run, offline too, and for the server, which
//! renders the first page and runs its `#[server]` functions. Calls go to the server as `POST`s,
//! or over one two-way socket with `Ui::new().socket()`, on which the server can also push.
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
//! /// Runs on the server; the browser build calls it.
//! #[server]
//! pub async fn save_count(count: i64) -> Result<i64, ServerError> {
//!     unscripted_ui::changed("counter");
//!     Ok(count)
//! }
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::future::Future;
#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub use unscripted_ui_macros::{Component, actions, server};

#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod browser;
#[cfg(not(target_arch = "wasm32"))]
mod server;
#[cfg(not(target_arch = "wasm32"))]
pub mod testing;

#[cfg(target_arch = "wasm32")]
pub use browser::{dispatch, dispatch_to, navigate, redirect};
#[cfg(not(target_arch = "wasm32"))]
pub use server::{
    Ui, changed, changed_to_others, dispatch, dispatch_to, mount, navigate, on_disconnect, page, publish, publish_to_others,
    redirect, render, request, stream, validate,
};

/// The docs that ship with this version, as `(page, markdown)` pairs: `README` (the index, whose
/// `## Section` lists of `- [Title](page.md)` links are the table of contents) and one entry
/// per page. An app can serve them, so its docs always match the version it runs.
#[cfg(not(target_arch = "wasm32"))]
pub fn docs() -> &'static [(&'static str, &'static str)] {
    macro_rules! pages {
        ($($page:literal),* $(,)?) => { &[$(($page, include_str!(concat!("../docs/", $page, ".md")))),*] };
    }
    pages![
        "README", "quickstart", "installation", "coming-from-livewire", "components", "properties", "actions",
        "server-functions", "forms", "events", "lifecycle-hooks", "nested-components", "loading-states", "polling",
        "file-uploads", "streaming", "navigation", "live-updates", "server-rendering", "websockets", "offline",
        "security", "testing", "how-it-works", "reference",
    ]
}

#[doc(hidden)]
pub mod __private {
    pub use serde_json::Value as Json;

    #[cfg(target_arch = "wasm32")]
    pub use crate::browser::call;
    #[cfg(not(target_arch = "wasm32"))]
    pub use crate::server::{Kind, ServerFn, answer};
    #[cfg(not(target_arch = "wasm32"))]
    pub use inventory;
    #[cfg(target_arch = "wasm32")]
    pub use unscripted;

    /// What an action returns: run by the browser, or by `testing` on the server.
    pub type LocalFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T>>>;

    pub fn to_json<T: serde::Serialize>(value: &T) -> Json {
        serde_json::to_value(value).unwrap_or(Json::Null)
    }
}

/// The browser's entry point, in your components crate's `lib.rs`: the components its pages may
/// hold. It does nothing in the server build, where `#[derive(Component)]` registers each one.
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
///
/// Its template gets `error("field")` and `errors` for the field errors, so a field can't be
/// called `error` or `errors`:
///
/// ```compile_fail
/// # use serde::{Deserialize, Serialize};
/// # use unscripted_ui::{Component, actions};
/// #[derive(Serialize, Deserialize, Default, Component)]
/// #[component(template = "tests/templates/tag.html")]
/// pub struct Signup {
///     pub error: String, // a component can't have a field called `error`
/// }
/// # #[actions]
/// # impl Signup {}
/// ```
pub trait Component: Actions + Serialize + DeserializeOwned + Default + Send + 'static {
    /// Its name on the page, in `u-component`, and in `component("...")`.
    const NAME: &'static str;
    /// Its template, compiled in.
    const TEMPLATE: &'static str;
    /// The Laravel view `page::<C>` renders it in, which outputs it with `{{ slot }}`.
    const LAYOUT: &'static str;
    /// Its `#[url]` fields: kept in the query string.
    const URL: &'static [&'static str];
    /// Its `#[reactive]` fields: a child takes its parent's new values for them.
    const REACTIVE: &'static [&'static str];
}

/// A component's actions and hooks. Implement it with `#[actions]` on the component's `impl`.
pub trait Actions: Sized {
    /// What the component listens for: its actions' `#[on(...)]` attributes.
    const LISTENERS: &'static [Listener] = &[];

    #[doc(hidden)]
    fn __dispatch(this: std::rc::Rc<RefCell<Self>>, method: String, args: Vec<Json>) -> __private::LocalFuture<Result<(), ServerError>>;

    /// The `mount` hook, on the server.
    #[cfg(not(target_arch = "wasm32"))]
    #[doc(hidden)]
    fn __mount(&mut self) -> Pin<Box<dyn Future<Output = Result<(), ServerError>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
}

/// An action's `#[on("saved")]`, `#[on(changed = "todos")]` or `#[on(push = "rooms.{id}")]`.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// `event`, `changed` or `push`.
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

/// A file the page uploaded with `u-model` on `<input type="file">`, as a component's field
/// (`Option<Upload>`, or `Vec<Upload>` for `multiple`). Pass it to a `#[server]` function, which
/// stores it: `upload.store("avatars")`.
///
/// `name`, `size` and `content_type` are here for the template to show. They come from the
/// browser: on the server, the methods read them from the encrypted `token` instead, which only
/// the server can open, so a page can't point an upload at another file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Upload {
    pub token: String,
    pub name: String,
    pub size: u64,
    pub content_type: Option<String>,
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
    env.add_function("component", component_function);
    // Every component's template, up front: a child's can't be added while its parent renders.
    // (In the browser, `start!` adds them.)
    #[cfg(not(target_arch = "wasm32"))]
    for (name, source) in server::templates() {
        // A template that doesn't parse says so when it's rendered.
        let _ = env.add_template(name, source);
    }
    env
}

/// `{{ component("name", props, key=..., lazy=true, placeholder="Loading…") }}`: a child
/// component, mounted from its `Default` with the props over it.
pub(crate) fn component_function(
    name: String,
    props: Option<minijinja::Value>,
    kwargs: minijinja::value::Kwargs,
) -> Result<minijinja::Value, minijinja::Error> {
    let fail = |message: String| minijinja::Error::new(minijinja::ErrorKind::InvalidOperation, message);
    let key: Option<minijinja::Value> = kwargs.get("key")?;
    let lazy: Option<bool> = kwargs.get("lazy")?;
    let placeholder: Option<minijinja::Value> = kwargs.get("placeholder")?;
    kwargs.assert_all_used()?;
    // HTML when the template marks it safe (`placeholder=html|safe`), text otherwise.
    let placeholder = placeholder.map(|p| if p.is_safe() { p.to_string() } else { escape(&p.to_string()) });
    let props = props.as_ref().map(value_to_json).unwrap_or(Json::Null);
    let child = Child { name, props, key: key.map(|k| k.to_string()), lazy: lazy.unwrap_or(false), placeholder };
    #[cfg(target_arch = "wasm32")]
    let html = browser::child(child);
    #[cfg(not(target_arch = "wasm32"))]
    let html = server::child(child);
    html.map(minijinja::Value::from_safe_string).map_err(fail)
}

/// JSON as a template value. Converted by hand: some apps' dependencies turn on serde_json's
/// `arbitrary_precision`, which serializes numbers as maps.
fn json_to_value(json: &Json) -> minijinja::Value {
    match json {
        Json::Null => minijinja::Value::from(()),
        Json::Bool(b) => minijinja::Value::from(*b),
        Json::Number(n) => n
            .as_i64()
            .map(minijinja::Value::from)
            .or_else(|| n.as_u64().map(minijinja::Value::from))
            .unwrap_or_else(|| minijinja::Value::from(n.as_f64().unwrap_or_default())),
        Json::String(text) => minijinja::Value::from(text.as_str()),
        Json::Array(items) => minijinja::Value::from(items.iter().map(json_to_value).collect::<Vec<_>>()),
        Json::Object(map) => minijinja::Value::from_iter(map.iter().map(|(k, v)| (k.clone(), json_to_value(v)))),
    }
}

/// A template value as JSON. (Serializing it with serde while a template renders gives
/// MiniJinja's own handles, not the values.)
fn value_to_json(value: &minijinja::Value) -> Json {
    use minijinja::value::ValueKind;
    match value.kind() {
        ValueKind::Undefined | ValueKind::None => Json::Null,
        ValueKind::Bool => Json::Bool(value.is_true()),
        ValueKind::Number => {
            if let Ok(n) = i64::try_from(value.clone()) {
                Json::from(n)
            } else {
                f64::try_from(value.clone()).ok().and_then(serde_json::Number::from_f64).map_or(Json::Null, Json::Number)
            }
        }
        ValueKind::String => Json::String(value.as_str().unwrap_or_default().to_owned()),
        ValueKind::Seq | ValueKind::Iterable => Json::Array(value.try_iter().map(|items| items.map(|item| value_to_json(&item)).collect()).unwrap_or_default()),
        // A number from serde_json with `arbitrary_precision`, if it got in as a map.
        ValueKind::Map if value.get_attr("$serde_json::private::Number").is_ok_and(|n| !n.is_undefined()) => {
            let text = value.get_attr("$serde_json::private::Number").map(|n| n.to_string()).unwrap_or_default();
            serde_json::from_str(&text).unwrap_or(Json::Null)
        }
        ValueKind::Map => Json::Object(
            value
                .try_iter()
                .map(|keys| keys.map(|key| (key.to_string(), value_to_json(&value.get_item(&key).unwrap_or_default()))).collect())
                .unwrap_or_default(),
        ),
        _ => Json::String(value.to_string()),
    }
}

/// A `component(...)` call in a template.
pub(crate) struct Child {
    pub(crate) name: String,
    pub(crate) props: Json,
    pub(crate) key: Option<String>,
    pub(crate) lazy: bool,
    /// What a lazy child shows until it loads, as HTML: escaped already unless marked safe.
    pub(crate) placeholder: Option<String>,
}

/// The component's `Default`, with `props` (a map, by field) over it.
pub(crate) fn with_props<C: Component>(props: &Json) -> Result<Json, String> {
    let mut state = serde_json::to_value(C::default()).map_err(|e| format!("{} can't be serialized: {e}", C::NAME))?;
    match props {
        Json::Null => {}
        Json::Object(props) => {
            for (key, value) in props {
                set_path(&mut state, key, value.clone());
            }
        }
        _ => return Err(format!("{}'s props must be a map", C::NAME)),
    }
    Ok(state)
}

/// Adds templates to the environment before anything renders: a child's template can't be
/// added while its parent's render has the environment.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn preload(templates: impl Iterator<Item = (&'static str, &'static str)>) {
    TEMPLATES.with(|env| {
        let mut env = env.borrow_mut();
        for (name, source) in templates {
            if env.get_template(name).is_err() {
                // A template that doesn't parse says so when it's rendered.
                let _ = env.add_template(name, source);
            }
        }
    });
}

/// Removes the field errors for `path` and for paths under it: the user has just changed it.
pub(crate) fn clear_errors(errors: &mut BTreeMap<String, Vec<String>>, path: &str) {
    errors.retain(|field, _| field != path && !field.strip_prefix(path).is_some_and(|rest| rest.starts_with('.')));
}

/// Renders a component's template with its state, and `errors` for `error("field")`.
pub(crate) fn render_template<C: Component>(component: &C, errors: &BTreeMap<String, Vec<String>>) -> Result<String, String> {
    let mut context = serde_json::to_value(component).map_err(|e| format!("{} can't be serialized: {e}", C::NAME))?;
    if let Json::Object(map) = &mut context {
        // `derive(Component)` refuses these field names; a `#[serde(rename)]` can still make them.
        for taken in ["error", "errors"] {
            if map.contains_key(taken) {
                return Err(format!(
                    "{} has a field called `{taken}`, which its template can't see: `error(\"field\")` and `errors` are the field errors. Rename the field",
                    C::NAME
                ));
            }
        }
        map.insert("errors".into(), serde_json::to_value(errors).unwrap_or_default());
    }
    if TEMPLATES.with(|t| t.borrow().get_template(C::NAME).is_err()) {
        TEMPLATES.with(|t| t.borrow_mut().add_template(C::NAME, C::TEMPLATE)).map_err(|e| format!("{}'s template: {e}", C::NAME))?;
    }
    // A child rendered inside this template reads the environment too, so only ever read it here.
    TEMPLATES.with(|templates| {
        let templates = templates.borrow();
        let template = templates.get_template(C::NAME).map_err(|e| e.to_string())?;
        template.render(json_to_value(&context)).map_err(|e| format!("{}'s template: {e:#}", C::NAME))
    })
}

/// The attributes a component's root element carries, besides its `u-id`.
pub(crate) fn root_attributes<C: Component>() -> String {
    let mut attributes = format!(r#" u-component="{}""#, C::NAME);
    if !C::URL.is_empty() {
        attributes.push_str(&format!(r#" u-url="{}""#, escape(&serde_json::json!(C::URL).to_string())));
    }
    attributes
}

/// Puts `attributes` in the first element tag of `html`, and returns that tag's name too.
pub(crate) fn with_root_attributes(html: &str, attributes: &str) -> Option<(String, String)> {
    let mut search = 0;
    while let Some(offset) = html[search..].find('<') {
        let start = search + offset;
        let rest = &html[start + 1..];
        if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let name_end = rest.find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')?;
            let at = start + 1 + name_end;
            return Some((format!("{}{attributes}{}", &html[..at], &html[at..]), rest[..name_end].to_owned()));
        }
        search = start + 1;
    }
    None
}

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

/// Sets a dotted path, such as `form.title` or `items.0.name`, in a JSON value.
pub(crate) fn set_path(target: &mut Json, path: &str, value: Json) {
    let mut current = target;
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        current = match current {
            Json::Array(items) => match segment.parse::<usize>() {
                Ok(index) if index < items.len() => &mut items[index],
                _ => return,
            },
            Json::Object(map) => map.entry(segment.to_owned()).or_insert(Json::Null),
            _ => return,
        };
        if last {
            *current = value;
            return;
        }
    }
}

/// A listener's topic, with each `{field}` filled from the component's state.
pub fn topic(pattern: &str, state: &Json) -> String {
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
        let (html, tag) = with_root_attributes("\n<div class=\"a\">x</div>", " u-x").unwrap();
        assert_eq!((html.as_str(), tag.as_str()), ("\n<div u-x class=\"a\">x</div>", "div"));
        assert!(with_root_attributes("text", " u-x").is_none());
    }

    #[test]
    fn dotted_paths_set_nested_values() {
        let mut state = serde_json::json!({ "form": { "title": "" }, "items": [{ "n": 1 }] });
        set_path(&mut state, "form.title", "Hi".into());
        set_path(&mut state, "items.0.n", 2.into());
        set_path(&mut state, "items.5.n", 2.into());
        assert_eq!(state, serde_json::json!({ "form": { "title": "Hi" }, "items": [{ "n": 2 }] }));
    }

    #[test]
    fn setting_a_field_clears_its_own_errors_only() {
        let mut errors: BTreeMap<String, Vec<String>> =
            ["form", "form.title", "form.titles", "form.title.0", "name"].iter().map(|f| ((*f).to_owned(), vec!["bad".to_owned()])).collect();
        clear_errors(&mut errors, "form.title");
        assert_eq!(errors.keys().collect::<Vec<_>>(), ["form", "form.titles", "name"]);
    }
}
