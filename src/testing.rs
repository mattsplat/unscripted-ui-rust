//! Testing components, as `Livewire::test` does. Actions are plain Rust, so a test runs them
//! natively: set fields, call actions, and check what the component renders, dispatches and
//! redirects to. The `#[server]` functions they call run for real, with no network in between.
//!
//! ```ignore
//! use unscripted_ui::testing::test;
//!
//! #[laravel::test(app = create)]
//! async fn adding_a_todo(_app: Application) {
//!     let mut todos = test::<Todos>(json!({})).await;
//!
//!     todos.set("draft", "").await.call("add", json!([])).await;
//!     todos.assert_has_errors("draft");
//!
//!     todos.set("draft", "Milk").await.call("add", json!([])).await;
//!     todos.assert_has_no_errors().assert_see("Milk").assert_set("draft", "").assert_dispatched("todo-added");
//! }
//! ```
//!
//! Run tests that call server functions in `#[laravel::test]`, which gives them the application.

use std::cell::{Ref, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use serde::Serialize;
use serde_json::Value as Json;

use crate::server::{Recorded, as_call};
use crate::{Component, ServerError, clear_errors, render_template, set_path, with_props};

/// A component in a test. See the [module](self) for an example.
pub struct Tested<C: Component> {
    component: Rc<RefCell<C>>,
    errors: BTreeMap<String, Vec<String>>,
    failure: Option<ServerError>,
    recorded: Recorded,
}

/// The component from its `Default`, with `props` over it, and its `mount` hook run, as for a
/// lazy child or `unscripted_ui::mount`.
///
/// # Panics
///
/// When the props don't fit, or `mount` fails.
pub async fn test<C: Component>(props: impl Serialize) -> Tested<C> {
    let props = serde_json::to_value(props).expect("the props can't be serialized");
    let state = with_props::<C>(&props).expect("the props don't fit");
    let mut component: C = serde_json::from_value(state).expect("the props don't fit");
    as_call(component.__mount()).await.0.expect("the mount hook failed");
    Tested { component: Rc::new(RefCell::new(component)), errors: BTreeMap::new(), failure: None, recorded: Recorded::default() }
}

impl<C: Component> Tested<C> {
    /// Sets a field, or a path in one, as `u-model` does, and runs the `updated` hook with the
    /// path. As in the browser, the field's own errors go, and other fields' stay unless the hook
    /// fails with errors of its own.
    pub async fn set(&mut self, path: &str, value: impl Serialize) -> &mut Self {
        {
            let mut component = self.component.borrow_mut();
            let mut state = serde_json::to_value(&*component).expect("the component can't be serialized");
            set_path(&mut state, path, serde_json::to_value(value).expect("the value can't be serialized"));
            *component = serde_json::from_value(state).unwrap_or_else(|e| panic!("`{path}` can't take that value: {e}"));
        }
        clear_errors(&mut self.errors, path);
        match self.run("$updated", vec![path.into()]).await {
            // Done, or there's no `updated` hook.
            Ok(()) => {}
            Err(error) if error.status == 404 => {}
            Err(error) if !error.errors.is_empty() => self.errors = error.errors,
            Err(error) => self.failure = Some(error),
        }
        self
    }

    /// Calls an action with its arguments, a JSON array, as `u-on` does.
    pub async fn call(&mut self, method: &str, args: Json) -> &mut Self {
        let args = match args {
            Json::Array(args) => args,
            Json::Null => vec![],
            other => vec![other],
        };
        let result = self.run(method, args).await;
        self.finish(result);
        self
    }

    async fn run(&mut self, method: &str, args: Vec<Json>) -> Result<(), ServerError> {
        let (result, recorded) = as_call(C::__dispatch(self.component.clone(), method.to_owned(), args)).await;
        self.recorded = recorded;
        result
    }

    fn finish(&mut self, result: Result<(), ServerError>) {
        self.failure = None;
        match result {
            Ok(()) => self.errors.clear(),
            Err(error) if !error.errors.is_empty() => self.errors = error.errors,
            Err(error) => {
                self.errors.clear();
                self.failure = Some(error);
            }
        }
    }

    /// The component.
    pub fn component(&self) -> Ref<'_, C> {
        self.component.borrow()
    }

    /// What the component renders now.
    pub fn html(&self) -> String {
        render_template(&*self.component.borrow(), &self.errors).expect("the template doesn't render")
    }

    /// The last action's error, if it failed with no field errors.
    pub fn failure(&self) -> Option<&ServerError> {
        self.failure.as_ref()
    }

    /// Asserts that the component shows the text, as written or HTML-escaped.
    #[track_caller]
    pub fn assert_see(&self, text: &str) -> &Self {
        let html = self.html();
        assert!(html.contains(text) || html.contains(&crate::escape(text)), "expected the component to show `{text}`:\n{html}");
        self
    }

    /// Asserts that the component doesn't show the text.
    #[track_caller]
    pub fn assert_dont_see(&self, text: &str) -> &Self {
        let html = self.html();
        assert!(!html.contains(text) && !html.contains(&crate::escape(text)), "expected the component not to show `{text}`:\n{html}");
        self
    }

    /// Asserts that a field, or a path in one, has the value.
    #[track_caller]
    pub fn assert_set(&self, path: &str, value: impl Serialize) -> &Self {
        let state = serde_json::to_value(&*self.component.borrow()).expect("the component can't be serialized");
        let actual = path.split('.').try_fold(&state, |value, key| value.get(key));
        let expected = serde_json::to_value(value).expect("the value can't be serialized");
        assert_eq!(actual, Some(&expected), "`{path}`");
        self
    }

    /// Asserts that the last action left a validation error on the field.
    #[track_caller]
    pub fn assert_has_errors(&self, field: &str) -> &Self {
        assert!(self.errors.contains_key(field), "expected an error for `{field}`, got {:?} (failure: {:?})", self.errors, self.failure);
        self
    }

    /// Asserts that the last action left no validation errors and didn't fail.
    #[track_caller]
    pub fn assert_has_no_errors(&self) -> &Self {
        assert!(self.errors.is_empty() && self.failure.is_none(), "expected no errors, got {:?} (failure: {:?})", self.errors, self.failure);
        self
    }

    /// Asserts that the last action dispatched the event.
    #[track_caller]
    pub fn assert_dispatched(&self, name: &str) -> &Self {
        assert!(self.recorded.dispatches.iter().any(|d| d.name == name), "expected `{name}` to be dispatched, got {:?}", self.recorded.dispatches);
        self
    }

    /// Asserts that the last action dispatched the event with the payload.
    #[track_caller]
    pub fn assert_dispatched_with(&self, name: &str, payload: impl Serialize) -> &Self {
        let payload = serde_json::to_value(payload).expect("the payload can't be serialized");
        assert!(
            self.recorded.dispatches.iter().any(|d| d.name == name && d.payload == payload),
            "expected `{name}` with {payload}, got {:?}",
            self.recorded.dispatches
        );
        self
    }

    /// Asserts that the last action didn't dispatch the event.
    #[track_caller]
    pub fn assert_not_dispatched(&self, name: &str) -> &Self {
        assert!(!self.recorded.dispatches.iter().any(|d| d.name == name), "expected `{name}` not to be dispatched");
        self
    }

    /// Asserts that the last action redirected (or navigated) to the URL.
    #[track_caller]
    pub fn assert_redirect(&self, url: &str) -> &Self {
        assert_eq!(self.recorded.redirect.as_deref().or(self.recorded.navigate.as_deref()), Some(url), "the redirect");
        self
    }
}
