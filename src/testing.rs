//! Testing components, as `Livewire::test` does: mount one, set its fields, call its actions, and
//! check what it renders, dispatches and redirects to. Each step is a real request to the routes
//! the page uses.
//!
//! ```ignore
//! use laravel::testing::prelude::*;
//! use unscripted_ui::testing::test;
//!
//! #[laravel::test(app = create)]
//! async fn adding_a_todo(app: Application) {
//!     let mut todos = test::<Todos>(&app, json!({})).await;
//!
//!     todos.set("form.title", "").call("add", json!([])).await.assert_has_errors("form.title");
//!     todos.set("form.title", "Milk").call("add", json!([])).await
//!         .assert_has_no_errors()
//!         .assert_see("Milk")
//!         .assert_set("form.title", "")
//!         .assert_dispatched("todo-added");
//! }
//! ```

use laravel::foundation::Application;
use laravel::testing::MakesHttpRequests;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::Component;
use crate::render::{LazyToken, new_id};

/// A component mounted for a test. See the [module](self) for an example.
pub struct Tested<'a> {
    app: &'a Application,
    html: String,
    reply: Value,
    updates: Map<String, Value>,
}

/// Mounts `C` with `props`, as `{{ component(...) }}` with `lazy=true` would: its `Default`, the
/// props, then its `mount` hook. The component must be registered with `Ui::component`.
///
/// # Panics
///
/// Panics when the component can't be mounted.
pub async fn test<C: Component>(app: &Application, props: impl Serialize) -> Tested<'_> {
    let props = serde_json::to_value(props).expect("the props can't be serialized");
    let token = laravel::crypt::encrypt(LazyToken { c: C::VIEW.to_owned(), p: props, id: new_id() })
        .expect("the props can't be encrypted");
    let response = app.post("/unscripted/mount").json(json!({ "update": json!({ "token": token }).to_string() })).await;
    assert!(response.status().is_success(), "{} didn't mount: {}\n{}", C::VIEW, response.status(), response.text());
    let html = response.json()["html"].as_str().unwrap_or_default().to_owned();
    Tested { app, html, reply: Value::Null, updates: Map::new() }
}

impl Tested<'_> {
    /// Sets a field, or a path in one, as `u-model` would, for the next [`call`](Self::call).
    pub fn set(&mut self, path: &str, value: impl Serialize) -> &mut Self {
        self.updates.insert(path.to_owned(), serde_json::to_value(value).expect("the value can't be serialized"));
        self
    }

    /// Calls an action with its arguments, a JSON array, as `u-on` would.
    ///
    /// # Panics
    ///
    /// Panics when the request fails, such as for a `403` or a `500`. Use
    /// [`call_status`](Self::call_status) to check a failure.
    pub async fn call(&mut self, method: &str, args: Value) -> &mut Self {
        let status = self.call_status(method, args).await;
        assert!((200..300).contains(&status), "calling `{method}` failed with {status}: {}", self.reply);
        self
    }

    /// Renders the component again, with the fields [`set`](Self::set) so far.
    pub async fn refresh(&mut self) -> &mut Self {
        self.call("$refresh", json!([])).await
    }

    /// Calls an action and returns the response's status, for checking failures.
    pub async fn call_status(&mut self, method: &str, args: Value) -> u16 {
        let update = json!({
            "snapshot": self.attribute("u-snapshot"),
            "updates": std::mem::take(&mut self.updates),
            "calls": [{ "method": method, "args": args }],
        });
        let response = self.app.post("/unscripted/update").json(json!({ "update": update.to_string() })).await;
        let status = response.status().as_u16();
        let text = response.text();
        self.reply = serde_json::from_str(&text).unwrap_or(Value::String(text));
        if let Some(html) = self.reply.get("html").and_then(Value::as_str) {
            self.html = html.to_owned();
        }
        status
    }

    /// The component's element, as it last rendered.
    #[must_use]
    pub fn html(&self) -> &str {
        &self.html
    }

    /// The component's state, as it last rendered.
    #[must_use]
    pub fn state(&self) -> Value {
        serde_json::from_str(&self.attribute("u-data")).unwrap_or(Value::Null)
    }

    /// Asserts that the element contains the text, as written or HTML-escaped.
    #[track_caller]
    pub fn assert_see(&self, text: &str) -> &Self {
        assert!(self.sees(text), "expected the component to show `{text}`:\n{}", self.html);
        self
    }

    /// Asserts that the element doesn't contain the text.
    #[track_caller]
    pub fn assert_dont_see(&self, text: &str) -> &Self {
        assert!(!self.sees(text), "expected the component not to show `{text}`:\n{}", self.html);
        self
    }

    /// Asserts that a field, or a path in one such as `form.title`, has the value.
    #[track_caller]
    pub fn assert_set(&self, path: &str, value: impl Serialize) -> &Self {
        let expected = serde_json::to_value(value).expect("the value can't be serialized");
        let actual = path.split('.').try_fold(self.state(), |value, key| match value {
            Value::Array(items) => key.parse::<usize>().ok().and_then(|index| items.into_iter().nth(index)),
            Value::Object(mut map) => map.remove(key),
            _ => None,
        });
        assert_eq!(actual, Some(expected), "`{path}` isn't what was expected");
        self
    }

    /// Asserts that the last call left a validation error on the field.
    #[track_caller]
    pub fn assert_has_errors(&self, field: &str) -> &Self {
        assert!(self.reply["errors"].get(field).is_some(), "expected an error for `{field}`, got: {}", self.reply["errors"]);
        self
    }

    /// Asserts that the last call left no validation errors.
    #[track_caller]
    pub fn assert_has_no_errors(&self) -> &Self {
        assert!(self.reply.get("errors").is_none(), "expected no errors, got: {}", self.reply["errors"]);
        self
    }

    /// Asserts that the last call dispatched the event.
    #[track_caller]
    pub fn assert_dispatched(&self, name: &str) -> &Self {
        assert!(self.dispatched(name).is_some(), "expected `{name}` to be dispatched, got: {}", self.reply["dispatches"]);
        self
    }

    /// Asserts that the last call dispatched the event with the payload.
    #[track_caller]
    pub fn assert_dispatched_with(&self, name: &str, payload: impl Serialize) -> &Self {
        let payload = serde_json::to_value(payload).expect("the payload can't be serialized");
        assert_eq!(self.dispatched(name).map(|dispatch| &dispatch["payload"]), Some(&payload), "`{name}`'s payload");
        self
    }

    /// Asserts that the last call didn't dispatch the event.
    #[track_caller]
    pub fn assert_not_dispatched(&self, name: &str) -> &Self {
        assert!(self.dispatched(name).is_none(), "expected `{name}` not to be dispatched");
        self
    }

    /// Asserts that the last call redirected to the URL.
    #[track_caller]
    pub fn assert_redirect(&self, url: &str) -> &Self {
        assert_eq!(self.reply["redirect"].as_str(), Some(url), "the redirect");
        self
    }

    /// Whether the element has the text, as written or as the template escaped it.
    fn sees(&self, text: &str) -> bool {
        self.html.contains(text) || unescape(&self.html).contains(text)
    }

    fn dispatched(&self, name: &str) -> Option<&Value> {
        self.reply["dispatches"].as_array()?.iter().find(|dispatch| dispatch["name"] == name)
    }

    /// An attribute of the component's root element.
    fn attribute(&self, name: &str) -> String {
        let marker = format!(r#" {name}=""#);
        let start = self.html.find(&marker).map(|at| at + marker.len()).unwrap_or_default();
        let end = start + self.html[start..].find('"').unwrap_or_default();
        unescape(&self.html[start..end])
    }
}

fn unescape(html: &str) -> String {
    html.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&#x27;", "'")
        .replace("&#x2f;", "/")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}
