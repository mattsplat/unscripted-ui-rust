//! Livewire-style components for Laravel for Rust.
//!
//! A component is a struct and a Jinja template. The page renders it on the server; when someone
//! clicks or types, `ui.js` sends the component's state and the action to `/unscripted/update`,
//! which runs the action on the server, renders the template again, and the page morphs the
//! component's element in place.
//!
//! ```ignore
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Default, unscripted_ui::Component)]
//! #[component(view = "components.counter")]
//! pub struct Counter {
//!     pub count: i64,
//! }
//!
//! #[unscripted_ui::actions]
//! impl Counter {
//!     pub async fn increment(&mut self, by: i64) {
//!         self.count += by;
//!     }
//! }
//! ```
//!
//! - [`render`] and [`mount`] put a component in a page; [`page`] makes it the whole page.
//! - Templates mount components with `{{ component("components.counter", {"count": 5}) }}`.
//! - Inside an action: [`redirect`], [`dispatch`], [`dispatch_to`], [`stream`] and [`validate`].
//! - [`Upload`] is a file the browser uploaded with `u-model`.
//! - [`testing::test`] drives a component in a test.

mod render;
pub mod testing;
mod update;
mod upload;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::Request;
use laravel::validation::{InvalidInput, Validate, ValidationError};
use laravel::view::{Html, View, view};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use unscripted_ui_macros::{Component, actions};
pub use update::{dispatch, dispatch_to, redirect, stream, stream_replace};
pub use upload::Upload;

#[doc(hidden)]
pub mod __private {
    pub use laravel::Result;
    pub use laravel::http::Request;
    pub use serde_json::Value;
}

/// The future an action returns. The macros build these; you don't write them.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A struct the page can render and the browser can update. Derive it with
/// `#[derive(Component)]` and `#[component(view = "...")]`.
pub trait Component: Actions + Serialize + DeserializeOwned + Send + Sync + 'static {
    /// The template the component renders, such as `components.todos`. It also names the
    /// component in its snapshot.
    const VIEW: &'static str;

    /// The layout [`page`] renders the component in: `layouts.app` unless
    /// `#[component(layout = "...")]` names another. The layout outputs it with `{{ slot }}`.
    const LAYOUT: &'static str;

    /// The fields the browser may set with `u-model`: the struct's `pub` fields. The rest are
    /// still sent to the browser, but only actions can change them.
    const WRITABLE: &'static [&'static str];

    /// The `#[url]` fields: kept in the page's query string.
    const URL: &'static [&'static str];

    /// The `#[reactive]` fields: a child takes new values for them when its parent renders again.
    const REACTIVE: &'static [&'static str];
}

/// The component's actions: its `pub async fn`s, which the browser calls by name. Implement it
/// with `#[unscripted_ui::actions]` on the component's `impl` block.
pub trait Actions {
    /// What the component listens for: its actions' `#[on(...)]` attributes.
    const LISTENERS: &'static [Listener] = &[];

    /// The `#[stream]` actions, which may send text to the page while they run.
    const STREAMING: &'static [&'static str] = &[];

    /// Whether the component has a `mount` hook.
    const HAS_MOUNT: bool = false;

    #[doc(hidden)]
    fn __call<'a>(
        &'a mut self,
        request: &'a Request,
        method: &'a str,
        args: Vec<Value>,
    ) -> BoxFuture<'a, laravel::Result<()>>;

    #[doc(hidden)]
    fn __updated<'a>(&'a mut self, request: &'a Request, field: &'a str) -> BoxFuture<'a, laravel::Result<()>> {
        let _ = (request, field);
        Box::pin(async { Ok(()) })
    }

    #[doc(hidden)]
    fn __mount<'a>(&'a mut self, request: &'a Request) -> BoxFuture<'a, laravel::Result<()>> {
        let _ = request;
        Box::pin(async { Ok(()) })
    }
}

/// An action's `#[on("saved")]` or `#[on(private = "orders.{order_id}", event = "OrderShipped")]`:
/// when a component dispatches that event, or it's broadcast on that channel, the page calls the
/// action with the event's payload.
#[derive(Debug, Clone, Copy)]
pub struct Listener {
    /// `event` for a component event; `public`, `private` or `presence` for a broadcast.
    pub kind: &'static str,
    /// A broadcast's channel, without its `private-` or `presence-` prefix; empty for an event.
    /// `{field}` is filled from the component's state, as in `orders.{order_id}`.
    pub channel: &'static str,
    /// The event's name, such as `saved` or `OrderShipped`.
    pub event: &'static str,
    /// The action to call.
    pub method: &'static str,
}

/// What an action may return: nothing, or a `Result` whose error Laravel can handle.
pub trait ActionResult {
    #[doc(hidden)]
    fn __into(self) -> laravel::Result<()>;
}

impl ActionResult for () {
    fn __into(self) -> laravel::Result<()> {
        Ok(())
    }
}

impl<E: Into<laravel::Error>> ActionResult for Result<(), E> {
    fn __into(self) -> laravel::Result<()> {
        self.map_err(Into::into)
    }
}

/// Reads an action's argument from what the browser sent. A missing argument is `null`, so an
/// `Option` parameter may be left out.
#[doc(hidden)]
pub fn __arg<T: DeserializeOwned>(method: &str, position: usize, value: Value) -> laravel::Result<T> {
    serde_json::from_value(value).map_err(|error| {
        laravel::abort_with(422, format!("Argument {} of `{method}` doesn't fit: {error}", position + 1))
    })
}

#[doc(hidden)]
pub fn __no_such_action(method: &str) -> laravel::Error {
    laravel::abort_with(404, format!("The component has no action called `{method}`."))
}

/// Validates a form struct that's one of the component's fields, naming its errors by their path
/// in the component, so `error("form.title")` finds the error for `u-model="form.title"`.
///
/// A component with only plain fields can derive `Validate` itself and call `self.validate()`.
/// One that also holds records, such as a `Vec<Todo>`, can't: every field of a `Validate` struct
/// must be a form field. Put the inputs in a struct of their own instead.
///
/// ```ignore
/// pub async fn add(&mut self) -> laravel::Result<()> {
///     unscripted_ui::validate(&self.form, "form").await?;
///     // ...
/// }
/// ```
pub async fn validate<T: Validate + Sync>(form: &T, path: &str) -> laravel::Result<()> {
    match form.validate().await {
        Ok(()) => Ok(()),
        Err(ValidationError::Invalid(invalid)) => {
            let mut errors = InvalidInput::new();
            for (field, messages) in invalid.errors() {
                for message in messages {
                    errors.add(format!("{path}.{field}"), message.clone());
                }
            }
            Err(errors.into())
        }
        Err(ValidationError::Failed(error)) => Err(error),
    }
}

/// Renders a component as it is, for a page. Pass the result to your page's view with
/// `with_html`, and output it with `{{ name }}`. Its `mount` hook doesn't run: use [`mount`] for
/// that.
///
/// ```ignore
/// pub async fn index() -> laravel::Result<View> {
///     let counter = unscripted_ui::render(&Counter { count: 0 })?;
///
///     Ok(view("home", ()).with_html("counter", counter))
/// }
/// ```
pub fn render<C: Component>(component: &C) -> laravel::Result<Html> {
    Ok(Html::raw(render::render_with(component, &InvalidInput::new(), render::new_id(), HashMap::new(), "")?.html))
}

/// Mounts a component for a page: its `Default`, with `props` over it, then its `#[url]` fields
/// from the request's query string, then its `mount` hook.
///
/// ```ignore
/// pub async fn index(request: Request) -> laravel::Result<View> {
///     let todos = unscripted_ui::mount::<Todos>(&request, json!({ "title": "Groceries" })).await?;
///
///     Ok(view("home", ()).with_html("todos", todos))
/// }
/// ```
pub async fn mount<C: Component + Default>(request: &Request, props: impl Serialize) -> laravel::Result<Html> {
    let props = serde_json::to_value(props)
        .map_err(|error| laravel::abort_with(500, format!("{}'s props can't be serialized: {error}", C::VIEW)))?;
    let component = render::mounted::<C>(request, props, true).await?;
    render(&component)
}

/// A route handler that renders the component as the whole page, inside its layout
/// (`#[component(layout = "...")]`, or `layouts.app`), which outputs it with `{{ slot }}`.
///
/// ```ignore
/// route.get("/todos", unscripted_ui::page::<Todos>);
/// ```
pub async fn page<C: Component + Default>(request: Request) -> laravel::Result<View> {
    let html = mount::<C>(&request, Value::Null).await?;
    Ok(view(C::LAYOUT, ()).with_html("slot", html))
}

/// Registers the routes, `ui.js`, the `component(...)` template function, and your components.
/// Add it in `src/app.rs`:
///
/// ```ignore
/// .with_providers(|providers| {
///     providers.add(unscripted_ui::Ui::new().component::<Counter>());
/// })
/// ```
#[derive(Default)]
pub struct Ui {
    components: HashMap<&'static str, Entry>,
}

/// What the routes and the template function need to know about a component type.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub(crate) update: update::Handler,
    pub(crate) mount: render::Mount,
    pub(crate) lazy: render::LazyMount,
    pub(crate) streaming: &'static [&'static str],
    pub(crate) reactive: &'static [&'static str],
    pub(crate) has_mount: bool,
}

/// The registered components, by view name.
#[derive(Clone, Default)]
pub(crate) struct Components(pub(crate) Arc<HashMap<&'static str, Entry>>);

impl Ui {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets pages and templates mount components of this type, and the browser update them.
    /// A component mounted from a template starts from its `Default`.
    #[must_use]
    pub fn component<C: Component + Default>(mut self) -> Self {
        self.components.insert(
            C::VIEW,
            Entry {
                update: |request, snapshot, update| Box::pin(update::handle::<C>(request, snapshot, update)),
                mount: render::mount_child::<C>,
                lazy: |request, props, id| Box::pin(render::mount_lazy::<C>(request, props, id)),
                streaming: C::STREAMING,
                reactive: C::REACTIVE,
                has_mount: C::HAS_MOUNT,
            },
        );
        self
    }
}

impl ServiceProvider for Ui {
    fn register(&self, app: &mut Registrar) {
        let components = Components(Arc::new(self.components.clone()));
        let shared = components.clone();
        app.singleton(move |_| {
            let components = shared.clone();
            async move { Ok(components) }
        });
        app.routing().web(|route| {
            route.post("/unscripted/update", update::update);
            route.post("/unscripted/mount", render::lazy);
            route.post("/unscripted/upload", upload::upload);
        });
        app.routing().assets("unscripted", laravel::embed!("resources/js"));
        app.views().minijinja(move |environment| render::register_function(environment, components.clone()));
    }
}
