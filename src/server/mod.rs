//! The server's side: the first render, the `#[server]` functions, and the page's socket.
//!
//! - `GET /unscripted/socket`: the two-way socket. The page calls server functions on it
//!   (`{"id", "call", "args"}` → `{"id", "ok"}` or `{"id", "err"}`) and subscribes to topics
//!   (`{"subscribe": [...]}`); the server publishes to them (`{"push", "data"}`) whenever it
//!   likes.
//! - `POST /unscripted/call`: the same call, for a page with no socket.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::request::Parts;
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoResponse, Json as JsonResponse, Request, Response};
use laravel::validation::{InvalidInput, ValidationError};
use laravel::view::Html;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::sync::{broadcast, mpsc};

use crate::{Component, ServerError, escape, render_template, with_root_attributes};

// ---- #[server] functions ------------------------------------------------------------------------

pub type ServerFuture = Pin<Box<dyn Future<Output = Result<Json, ServerError>> + Send>>;

/// How the page calls a `#[server]` function: its arguments, as JSON.
pub type Caller = fn(Vec<Json>) -> ServerFuture;

/// A `#[server]` function, registered by the macro.
pub struct ServerFn {
    pub name: &'static str,
    pub call: Caller,
}

inventory::collect!(ServerFn);

static SERVER_FNS: LazyLock<HashMap<&'static str, Caller>> =
    LazyLock::new(|| inventory::iter::<ServerFn>().map(|f| (f.name, f.call)).collect());

/// A server function's result, for the page.
pub fn answer<T: Serialize>(result: Result<T, ServerError>) -> Result<Json, ServerError> {
    result.and_then(|value| serde_json::to_value(value).map_err(|e| ServerError::new(500, format!("the answer can't be serialized: {e}"))))
}

impl From<laravel::Error> for ServerError {
    fn from(error: laravel::Error) -> Self {
        let status = error.status().as_u16();
        if let Some(invalid) = error.downcast_ref::<InvalidInput>() {
            let errors = invalid.errors().iter().map(|(field, messages)| (field.clone(), messages.clone())).collect();
            let message = invalid.errors().values().flatten().next().cloned().unwrap_or_else(|| "The input isn't valid.".into());
            return Self { status: 422, message, errors };
        }
        let message = if status >= 500 && !laravel::config().app.debug {
            tracing::error!(%error, "A #[server] function failed");
            "Server Error".to_owned()
        } else {
            error.to_string()
        };
        Self::new(status, message)
    }
}

impl From<ValidationError> for ServerError {
    fn from(error: ValidationError) -> Self {
        laravel::Error::from(error).into()
    }
}

impl From<InvalidInput> for ServerError {
    fn from(error: InvalidInput) -> Self {
        laravel::Error::from(error).into()
    }
}

tokio::task_local! {
    /// The request the current call came on: the socket's handshake, or the `POST`.
    static CURRENT: Arc<Parts>;
}

/// The request the current server function was called on, for `request.user()` and
/// `request.authorize(...)`. Over the socket, it's the socket's handshake: the session as it was
/// when the page connected. Changes to the session made in a server function aren't saved.
///
/// # Panics
///
/// Outside a `#[server]` function.
#[must_use]
pub fn request() -> Request {
    CURRENT
        .try_with(|parts| {
            let mut request = axum::http::Request::new(Body::empty());
            *request.method_mut() = parts.method.clone();
            *request.uri_mut() = parts.uri.clone();
            *request.version_mut() = parts.version;
            *request.headers_mut() = parts.headers.clone();
            *request.extensions_mut() = parts.extensions.clone();
            Request::from_http(request)
        })
        .expect("unscripted_ui::request() works only inside a #[server] function")
}

#[derive(Deserialize)]
struct Call {
    id: Json,
    call: String,
    #[serde(default)]
    args: Vec<Json>,
}

async fn run(parts: Arc<Parts>, call: Call) -> Json {
    let result = match SERVER_FNS.get(call.call.as_str()) {
        Some(function) => CURRENT.scope(parts, function(call.args)).await,
        None => Err(ServerError::new(404, format!("there's no server function called `{}`", call.call))),
    };
    match result {
        Ok(value) => json!({ "id": call.id, "ok": value }),
        Err(error) => json!({ "id": call.id, "err": error }),
    }
}

// ---- Publishing --------------------------------------------------------------------------------

/// What's published, for every socket: the topic, and the message to send.
static PUSHES: LazyLock<broadcast::Sender<Arc<(String, String)>>> = LazyLock::new(|| broadcast::channel(1024).0);

/// Sends `data` to every page subscribed to `topic`: their components' `#[on(push = "topic")]`
/// actions run with it. Call it from anywhere on the server: a `#[server]` function, a handler,
/// a job, a loop.
///
/// It reaches the pages connected to this server process. Pages that are offline miss it, so
/// send what they can catch up on later.
pub fn publish(topic: impl Into<String>, data: impl Serialize) {
    let topic = topic.into();
    let message = json!({ "push": topic, "data": serde_json::to_value(data).unwrap_or(Json::Null) }).to_string();
    // No sockets yet is fine.
    let _ = PUSHES.send(Arc::new((topic, message)));
}

/// `dispatch` in the server build: actions run only in the browser, so this is never called.
/// It's here so the actions in your components crate compile for the server too.
pub fn dispatch(_name: &str, _payload: impl Serialize) {}

// ---- Routes --------------------------------------------------------------------------------------

/// `GET /unscripted/socket`: upgrades to the page's socket. The handshake went through the
/// `web` middleware like any request, so the socket knows the session and the user.
async fn socket(request: Request) -> laravel::Result<Response> {
    // Browsers send cookies with a cross-site WebSocket handshake, and CSRF checks don't cover
    // it: only accept pages from this origin.
    if request.header("origin") != Some(request.origin().as_str()) {
        return Err(laravel::abort_with(403, "A page from another site can't open this socket."));
    }
    let (mut parts, _) = request.into_http().into_parts();
    let upgrade = WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .map_err(|error| laravel::abort_with(400, error.to_string()))?;

    // axum runs `on_upgrade` in a task of its own, without Laravel's context; hand the socket
    // to a task that has it.
    let (handoff, upgraded) = tokio::sync::oneshot::channel::<WebSocket>();
    let parts = Arc::new(parts);
    laravel::task::spawn(async move {
        if let Ok(socket) = upgraded.await {
            serve(socket, parts).await;
        }
    });
    let response = upgrade.on_upgrade(move |socket| async move {
        let _ = handoff.send(socket);
    });
    Ok(IntoResponse::into_response(response))
}

async fn serve(mut socket: WebSocket, parts: Arc<Parts>) {
    let mut pushes = PUSHES.subscribe();
    let mut topics: HashSet<String> = HashSet::new();
    // Each call runs in a task of its own, so a slow one doesn't hold up the rest; their answers
    // come back here to be sent.
    let (answers, mut answered) = mpsc::unbounded_channel::<String>();
    loop {
        tokio::select! {
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    let Ok(message) = serde_json::from_str::<Json>(&text) else { continue };
                    if let Some(wanted) = message.get("subscribe").and_then(Json::as_array) {
                        topics = wanted.iter().filter_map(Json::as_str).map(str::to_owned).collect();
                    } else if let Ok(call) = serde_json::from_value::<Call>(message) {
                        let (parts, answers) = (parts.clone(), answers.clone());
                        laravel::task::spawn(async move {
                            let _ = answers.send(run(parts, call).await.to_string());
                        });
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            Some(answer) = answered.recv() => {
                if socket.send(Message::Text(answer.into())).await.is_err() {
                    break;
                }
            }
            push = pushes.recv() => match push {
                Ok(push) if topics.contains(&push.0) => {
                    if socket.send(Message::Text(push.1.clone().into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
                _ => {}
            },
        }
    }
}

/// `POST /unscripted/call`: a server function call, for a page without its socket. The body is
/// `{"update": "<json>"}`, one JSON-encoded string, because Laravel's input middleware trims
/// strings and turns `""` into `null`.
async fn call(request: Request) -> laravel::Result<JsonResponse<Json>> {
    let body: Json = request.json()?;
    let call: Call = body
        .get("update")
        .and_then(Json::as_str)
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| laravel::abort_with(400, "That isn't a server call."))?;
    let (parts, _) = request.into_http().into_parts();
    Ok(JsonResponse(run(Arc::new(parts), call).await))
}

// ---- The first render ------------------------------------------------------------------------------

/// Renders a component for the first page load, with the same template the browser renders it
/// with. Pass it to your view with `with_html`; the browser picks it up from its state.
///
/// ```ignore
/// pub async fn home() -> laravel::Result<View> {
///     let counter = unscripted_ui::render(&Counter::default())?;
///     Ok(view("home", ()).with_html("counter", counter))
/// }
/// ```
pub fn render<C: Component>(component: &C) -> laravel::Result<Html> {
    let html = render_template(component, &Default::default()).map_err(|error| laravel::abort_with(500, error))?;
    let state = serde_json::to_string(component).map_err(|error| laravel::abort_with(500, error.to_string()))?;
    let attributes = format!(r#" u-component="{}" u-data="{}""#, escape(C::NAME), escape(&state));
    let html = with_root_attributes(&html, &attributes)
        .ok_or_else(|| laravel::abort_with(500, format!("{}'s template needs one root element", C::NAME)))?;
    Ok(Html::raw(html))
}

/// Registers the socket, the call route, `ui.js` and the runtime, and the `unscripted_scripts()`
/// template function. Add it in `src/app.rs`:
///
/// ```ignore
/// .with_providers(|providers| {
///     providers.add(unscripted_ui::Ui::new());
/// })
/// ```
#[derive(Default)]
pub struct Ui;

impl Ui {
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

impl ServiceProvider for Ui {
    fn register(&self, app: &mut Registrar) {
        app.routing().web(|route| {
            route.get("/unscripted/socket", socket);
            route.post("/unscripted/call", call);
        });
        app.routing().assets("unscripted", laravel::embed!("resources/js"));
        // `{{ unscripted_scripts("/app.wasm") }}` in the layout: ui.js, the runtime, and your
        // components' .wasm.
        app.views().minijinja(|environment| {
            environment.add_function("unscripted_scripts", |wasm: String| {
                let tag = |path: &str| format!(r#"<script src="{}"></script>"#, escape(&laravel::url::vendor_asset("unscripted", path)));
                laravel::view::minijinja::Value::from_safe_string(format!(
                    "{}\n<script type=\"application/rust\" src=\"{}\"></script>\n{}",
                    tag("ui.js"),
                    escape(&wasm),
                    tag("runtime/auto.js"),
                ))
            });
        });
    }
}
