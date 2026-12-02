//! The server's side: the first render, `#[server]` functions, and keeping pages up to date.
//!
//! Routes (all in the `web` group):
//! - `POST /unscripted/call`: a server function call, `{"id", "call", "args"}` → `{"id", "ok"}` or
//!   `{"id", "err"}`.
//! - `POST /unscripted/changes`: polling. The page sends the topics it listens to, with the
//!   versions it has seen; the answer has their versions now.
//! - `POST /unscripted/upload`: files from `u-model` file inputs.
//! - `GET /unscripted/socket`, with `Ui::new().socket()`: the two-way socket. Calls go up it, and
//!   `changed` and `publish` come down it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::request::Parts;
use laravel::container::{Inject, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoResponse, Json as JsonResponse, Request, Response, UploadedFile};
use laravel::validation::{InvalidInput, Validate, ValidationError};
use laravel::view::{Html, View, view};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use tokio::sync::{broadcast, mpsc};

use crate::{Child, Component, ServerError, Upload, escape, render_template, root_attributes, with_props, with_root_attributes};

// ---- Settings ------------------------------------------------------------------------------------

type Check = Arc<dyn Fn(Request, HashMap<String, String>) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// Registers the routes, `ui.js` and the runtime, and the `unscripted_scripts()` and
/// `component()` template functions. Add it in `src/app.rs`:
///
/// ```ignore
/// .with_providers(|providers| {
///     providers.add(unscripted_ui::Ui::new());            // POSTs, and polling for changes
///     // providers.add(unscripted_ui::Ui::new().socket()); // one two-way socket instead
/// })
/// ```
#[derive(Clone)]
pub struct Ui {
    socket: bool,
    poll: u32,
    private: Vec<(String, Check)>,
}

impl Default for Ui {
    fn default() -> Self {
        Self { socket: false, poll: 5000, private: Vec::new() }
    }
}

impl Ui {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Calls go over one two-way socket, and `changed` and `publish` are pushed down it. Without
    /// it, calls are `POST`s and pages poll for changes. `publish` needs the socket.
    #[must_use]
    pub fn socket(mut self) -> Self {
        self.socket = true;
        self
    }

    /// How often pages without the socket ask what changed, in milliseconds: 5000 unless set.
    #[must_use]
    pub fn poll(mut self, ms: u32) -> Self {
        self.poll = ms;
        self
    }

    /// Topics matching `pattern`, such as `orders.{order}`, are private: a page may listen to one
    /// only when `check` says so. It gets the request (with the session and user) and the
    /// pattern's parameters. Other topics are public.
    ///
    /// ```ignore
    /// Ui::new().socket().private("orders.{order}", |request, params| async move {
    ///     let Ok(Some(user)) = request.user::<User>().await else { return false };
    ///     Order::find(params["order"].parse().unwrap_or(0)).await.is_ok_and(|o| o.user_id == user.id)
    /// })
    /// ```
    #[must_use]
    pub fn private<F, Fut>(mut self, pattern: &str, check: F) -> Self
    where
        F: Fn(Request, HashMap<String, String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = bool> + Send + 'static,
    {
        let check = Arc::new(move |request, params| Box::pin(check(request, params)) as Pin<Box<dyn Future<Output = bool> + Send>>);
        self.private.push((pattern.to_owned(), check));
        self
    }

    /// Whether a page with this request may listen to `topic`.
    async fn allows(&self, parts: &Arc<Parts>, topic: &str) -> bool {
        for (pattern, check) in &self.private {
            if let Some(params) = matches(pattern, topic) {
                return check(rebuild(parts), params).await;
            }
        }
        true
    }
}

/// The parameters of `pattern` (such as `orders.{order}`) in `topic`, if it matches.
fn matches(pattern: &str, topic: &str) -> Option<HashMap<String, String>> {
    let (patterns, topics): (Vec<&str>, Vec<&str>) = (pattern.split('.').collect(), topic.split('.').collect());
    if patterns.len() != topics.len() {
        return None;
    }
    let mut params = HashMap::new();
    for (p, t) in patterns.iter().zip(&topics) {
        if let Some(name) = p.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
            params.insert(name.to_owned(), (*t).to_owned());
        } else if p != t {
            return None;
        }
    }
    Some(params)
}

impl ServiceProvider for Ui {
    fn register(&self, app: &mut Registrar) {
        let settings = self.clone();
        app.singleton(move |_| {
            let settings = settings.clone();
            async move { Ok(settings) }
        });
        let socket = self.socket;
        app.routing().web(move |route| {
            route.post("/unscripted/call", call);
            route.post("/unscripted/changes", changes);
            route.post("/unscripted/upload", upload);
            if socket {
                route.get("/unscripted/socket", connect);
            }
        });
        app.routing().assets("unscripted", laravel::embed!("resources/js"));
        let poll = self.poll;
        app.views().minijinja(move |environment| {
            // `{{ unscripted_scripts("/app.wasm") }}` in the layout: ui.js, your components'
            // .wasm, and the runtime that starts it.
            environment.add_function("unscripted_scripts", move |wasm: String| {
                let src = |path: &str| escape(&laravel::url::vendor_asset("unscripted", path));
                // `data-since`: how far topics' versions had got when this page was rendered, so the
                // page's first poll can tell what changed after.
                laravel::view::minijinja::Value::from_safe_string(format!(
                    "<script src=\"{}\" data-transport=\"{}\" data-poll=\"{poll}\" data-since=\"{}\"></script>\n<script type=\"application/rust\" src=\"{}\"></script>\n<script src=\"{}\"></script>",
                    src("ui.js"),
                    if socket { "socket" } else { "http" },
                    SEQUENCE.load(Ordering::Relaxed),
                    escape(&wasm),
                    src("runtime/auto.js"),
                ))
            });
            // `{{ component("todos", {...}) }}` in a page's view, as in a component's template.
            environment.add_function("component", crate::component_function);
        });
    }
}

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

/// What a running call needs to know: the request it came on, the socket it came over, where
/// its streamed text goes, and what it asks the page to do.
#[derive(Clone)]
struct Current {
    parts: Arc<Parts>,
    socket: Option<u64>,
    streams: Option<Streams>,
    effects: Arc<Mutex<Recorded>>,
}

/// Streamed text: sent on the socket as it comes, or kept for the `POST`'s answer.
#[derive(Clone)]
enum Streams {
    Socket { call: Json, out: mpsc::UnboundedSender<String> },
    Kept(Arc<Mutex<Vec<Json>>>),
}

tokio::task_local! {
    static CURRENT: Current;
}

fn rebuild(parts: &Parts) -> Request {
    let mut request = axum::http::Request::new(Body::empty());
    *request.method_mut() = parts.method.clone();
    *request.uri_mut() = parts.uri.clone();
    *request.version_mut() = parts.version;
    *request.headers_mut() = parts.headers.clone();
    *request.extensions_mut() = parts.extensions.clone();
    Request::from_http(request)
}

/// The request the current server function (or `mount` hook) was called on, for
/// `request.user()` and `request.authorize(...)`. Over the socket, it's the socket's handshake:
/// the session as it was when the page connected. Session changes made here aren't saved.
///
/// # Panics
///
/// Outside a `#[server]` function or a `mount` hook.
#[must_use]
pub fn request() -> Request {
    CURRENT
        .try_with(|current| rebuild(&current.parts))
        .expect("unscripted_ui::request() works only inside a #[server] function or a mount hook")
}

/// Sends text to the calling component's `u-stream="to"` element while the server function
/// runs, such as an AI model's reply as it arrives. Over the socket it arrives as it's sent;
/// over a `POST`, all at once, just before the answer.
pub fn stream(to: &str, text: impl std::fmt::Display) {
    let chunk = json!({ "to": to, "text": text.to_string() });
    let sent = CURRENT.try_with(|current| match &current.streams {
        Some(Streams::Socket { call, out }) => {
            let _ = out.send(json!({ "stream": chunk, "id": call }).to_string());
        }
        Some(Streams::Kept(kept)) => kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(chunk.clone()),
        None => {}
    });
    if sent.is_err() {
        tracing::warn!("unscripted_ui::stream works only inside a #[server] function; this call did nothing");
    }
}

#[derive(Deserialize)]
struct Call {
    id: Json,
    call: String,
    #[serde(default)]
    args: Vec<Json>,
}

async fn run(current: Current, call: Call) -> Json {
    let effects = current.effects.clone();
    let result = CURRENT
        .scope(current, async {
            if call.call == "unscripted::mount" {
                return mount_lazy(call.args).await;
            }
            match SERVER_FNS.get(call.call.as_str()) {
                Some(function) => function(call.args).await,
                None => Err(ServerError::new(404, format!("there's no server function called `{}`", call.call))),
            }
        })
        .await;
    let mut answer = match result {
        Ok(value) => json!({ "id": call.id, "ok": value }),
        Err(error) => json!({ "id": call.id, "err": error }),
    };
    // `dispatch`, `redirect` and the like: the page applies them once the answer is in.
    let effects = std::mem::take(&mut *effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    if !effects.is_empty() {
        answer["effects"] = serde_json::to_value(effects).unwrap_or_default();
    }
    answer
}

/// Validates a form struct, naming its errors by their path in the component, so
/// `error("form.title")` finds the error for `u-model="form.title"`.
pub async fn validate<T: Validate + Sync>(form: &T, path: &str) -> Result<(), ServerError> {
    match form.validate().await {
        Ok(()) => Ok(()),
        Err(ValidationError::Invalid(invalid)) => {
            let errors: std::collections::BTreeMap<String, Vec<String>> =
                invalid.errors().iter().map(|(field, messages)| (format!("{path}.{field}"), messages.clone())).collect();
            let message = errors.values().flatten().next().cloned().unwrap_or_default();
            Err(ServerError { status: 422, message, errors })
        }
        Err(ValidationError::Failed(error)) => Err(error.into()),
    }
}

// ---- Keeping pages up to date ---------------------------------------------------------------------

/// What goes to every connected page: the topic, the message, and the socket to leave out.
struct Outgoing {
    topic: String,
    text: String,
    except: Option<u64>,
}

static OUTGOING: LazyLock<broadcast::Sender<Arc<Outgoing>>> = LazyLock::new(|| broadcast::channel(1024).0);
/// Each topic's version, for pages that poll: the [`SEQUENCE`] number of its last change.
static VERSIONS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);
/// Counts every change to any topic. A page carries its value from when it was rendered, so its
/// first poll for a topic sees a change made since (a version above it).
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static NEXT_SOCKET: AtomicU64 = AtomicU64::new(1);

type Cleanup = Box<dyn FnOnce() + Send>;
/// Each open socket's [`on_disconnect`] cleanups, run when it closes.
static DISCONNECTS: LazyLock<Mutex<HashMap<u64, Vec<Cleanup>>>> = LazyLock::new(Default::default);

fn send(topic: String, text: String, except: Option<u64>) {
    // No sockets yet is fine.
    let _ = OUTGOING.send(Arc::new(Outgoing { topic, text, except }));
}

fn this_socket() -> Option<u64> {
    CURRENT.try_with(|current| current.socket).ok().flatten()
}

fn bump(topic: &str) {
    let mut versions = VERSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Under the lock, so a topic's version only goes up.
    versions.insert(topic.to_owned(), SEQUENCE.fetch_add(1, Ordering::Relaxed) + 1);
}

/// Runs `cleanup` when the socket the current call came over closes, for whatever the call set
/// up for that page, such as a place in an online list:
///
/// ```ignore
/// #[server]
/// pub async fn join(room: String, name: String) -> Result<(), ServerError> {
///     server::add_member(&room, &name);
///     unscripted_ui::on_disconnect(move || server::remove_member(&room, &name));
///     Ok(())
/// }
/// ```
///
/// Returns whether it will run. Over a `POST` there's no connection to watch, so `cleanup` is
/// dropped without running and this returns `false`: with `Ui::new()`, or while a page's socket
/// is down, expire what a page set up some other way, such as with a timeout. If the socket has
/// already closed, `cleanup` runs at once. It runs on the server, in the socket's task, so keep
/// it quick, and spawn anything slow.
pub fn on_disconnect(cleanup: impl FnOnce() + Send + 'static) -> bool {
    let Some(id) = this_socket() else { return false };
    let mut open = DISCONNECTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(cleanups) = open.get_mut(&id) {
        cleanups.push(Box::new(cleanup));
    } else {
        drop(open);
        cleanup();
    }
    true
}

/// The socket `id` closed: run its cleanups.
fn disconnected(id: u64) {
    let cleanups = DISCONNECTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id).unwrap_or_default();
    for cleanup in cleanups {
        cleanup();
    }
}

/// Tells every page listening to `topic` that it changed: their `#[on(changed = "topic")]`
/// actions run, and fetch what they show again with their own calls, so each page sees only
/// what it may. Works over polling and the socket. Call it from anywhere on the server.
pub fn changed(topic: impl Into<String>) {
    let topic = topic.into();
    bump(&topic);
    let text = json!({ "changed": topic }).to_string();
    send(topic, text, None);
}

/// [`changed`], leaving out the socket that made the current call, which knows already. Pages
/// that poll all hear it.
pub fn changed_to_others(topic: impl Into<String>) {
    let topic = topic.into();
    bump(&topic);
    let text = json!({ "changed": topic }).to_string();
    send(topic, text, this_socket());
}

/// Sends `data` to every page listening to `topic`: their `#[on(push = "topic")]` actions run
/// with it. For what changes too often to fetch again, such as players' positions. It needs
/// `Ui::new().socket()`: there's nothing to poll. Pages that are offline miss it, and it reaches
/// the pages connected to this server process.
pub fn publish(topic: impl Into<String>, data: impl Serialize) {
    let topic = topic.into();
    let text = json!({ "push": topic, "data": serde_json::to_value(data).unwrap_or(Json::Null) }).to_string();
    send(topic, text, None);
}

/// [`publish`], leaving out the socket that made the current call.
pub fn publish_to_others(topic: impl Into<String>, data: impl Serialize) {
    let topic = topic.into();
    let text = json!({ "push": topic, "data": serde_json::to_value(data).unwrap_or(Json::Null) }).to_string();
    send(topic, text, this_socket());
}

/// Reads a body ui.js sent as `{"update": "<json>"}`: one JSON-encoded string, because Laravel's
/// input middleware trims strings and turns `""` into `null`.
fn body<T: serde::de::DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let body: Json = request.json()?;
    body.get("update")
        .and_then(Json::as_str)
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| laravel::abort_with(400, "That isn't something ui.js sent."))
}

/// `POST /unscripted/call`.
async fn call(request: Request) -> laravel::Result<JsonResponse<Json>> {
    let call: Call = body(&request)?;
    let (parts, _) = request.into_http().into_parts();
    let kept = Arc::new(Mutex::new(Vec::new()));
    let current = Current { parts: Arc::new(parts), socket: None, streams: Some(Streams::Kept(kept.clone())), effects: Default::default() };
    let mut answer = run(current, call).await;
    let streams = std::mem::take(&mut *kept.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    if !streams.is_empty() {
        answer["streams"] = Json::Array(streams);
    }
    Ok(JsonResponse(answer))
}

/// `POST /unscripted/changes`: `{"topics": {"todos": 3}}` → `{"versions": {"todos": 4}}`, for the
/// topics this page may listen to.
async fn changes(settings: Inject<Ui>, request: Request) -> laravel::Result<JsonResponse<Json>> {
    #[derive(Deserialize)]
    struct Poll {
        topics: HashMap<String, u64>,
    }
    let poll: Poll = body(&request)?;
    let (parts, _) = request.into_http().into_parts();
    let parts = Arc::new(parts);
    let mut versions = serde_json::Map::new();
    for topic in poll.topics.keys() {
        if settings.allows(&parts, topic).await {
            let version = VERSIONS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(topic).copied().unwrap_or(0);
            versions.insert(topic.clone(), version.into());
        }
    }
    Ok(JsonResponse(json!({ "versions": versions })))
}

/// `GET /unscripted/socket`: upgrades to the page's socket. The handshake went through the `web`
/// middleware like any request, so the socket knows the session and the user.
async fn connect(settings: Inject<Ui>, request: Request) -> laravel::Result<Response> {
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
    let settings = (*settings).clone();
    laravel::task::spawn(async move {
        if let Ok(socket) = upgraded.await {
            serve(socket, parts, settings).await;
        }
    });
    let response = upgrade.on_upgrade(move |socket| async move {
        let _ = handoff.send(socket);
    });
    Ok(IntoResponse::into_response(response))
}

async fn serve(mut socket: WebSocket, parts: Arc<Parts>, settings: Ui) {
    let id = NEXT_SOCKET.fetch_add(1, Ordering::Relaxed);
    DISCONNECTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, Vec::new());
    let mut outgoing = OUTGOING.subscribe();
    let mut topics: HashSet<String> = HashSet::new();
    // Each call runs in a task of its own, so a slow one doesn't hold up the rest; their answers,
    // and streamed text, come back here to be sent.
    let (out, mut replies) = mpsc::unbounded_channel::<String>();
    loop {
        tokio::select! {
            message = socket.recv() => match message {
                Some(Ok(Message::Text(text))) => {
                    let Ok(message) = serde_json::from_str::<Json>(&text) else { continue };
                    if let Some(wanted) = message.get("subscribe").and_then(Json::as_array) {
                        topics.clear();
                        for topic in wanted.iter().filter_map(Json::as_str) {
                            if settings.allows(&parts, topic).await {
                                topics.insert(topic.to_owned());
                            }
                        }
                    } else if let Ok(call) = serde_json::from_value::<Call>(message) {
                        let streams = Streams::Socket { call: call.id.clone(), out: out.clone() };
                        let current = Current { parts: parts.clone(), socket: Some(id), streams: Some(streams), effects: Default::default() };
                        let out = out.clone();
                        laravel::task::spawn(async move {
                            let _ = out.send(run(current, call).await.to_string());
                        });
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            Some(reply) = replies.recv() => {
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    break;
                }
            }
            sent = outgoing.recv() => match sent {
                Ok(sent) if topics.contains(&sent.topic) && sent.except != Some(id) => {
                    if socket.send(Message::Text(sent.text.clone().into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
                _ => {}
            },
        }
    }
    disconnected(id);
}

// ---- Uploads ---------------------------------------------------------------------------------------

/// Where uploads wait on the default disk until a server function stores them: in a directory
/// for the hour they came, such as `unscripted-tmp/493500/`, so old ones go a directory at a time.
const WAITING: &str = "unscripted-tmp";
/// How many hours an upload waits for a server function to store it before it's deleted.
const KEEP_HOURS: u64 = 24;

#[derive(Serialize, Deserialize)]
struct Waiting {
    path: String,
    name: String,
    size: u64,
    content_type: Option<String>,
    /// The uploader's session: only a call in the same session can use the upload.
    session: Option<String>,
}

fn hours_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 3600)
}

/// Deletes the uploads that have waited more than a day: the hours' directories that old. The
/// upload route runs it, so there's no job to schedule; a listing of at most a day's worth of
/// directories is cheap.
async fn sweep() {
    use laravel::stream::StreamExt;
    let Ok(mut directories) = laravel::storage::directories(WAITING) else { return };
    let now = hours_now();
    while let Some(directory) = directories.next().await {
        let Ok(directory) = directory else { continue };
        let hour = directory.rsplit('/').next().and_then(|name| name.parse::<u64>().ok());
        if hour.is_some_and(|hour| hour + KEEP_HOURS < now)
            && let Err(error) = laravel::storage::delete_directory(&directory).await
        {
            tracing::warn!(%error, "couldn't delete old uploads in {directory}");
        }
    }
}

#[laravel::input]
#[validate(anyone)]
struct Files {
    files: Vec<UploadedFile>,
}

/// `POST /unscripted/upload`: keeps the files a `u-model` file input chose, and answers an
/// `Upload` for each, which the page puts in the field.
async fn upload(
    session: laravel::session::Session,
    laravel::validation::Valid(form): laravel::validation::Valid<Files>,
) -> laravel::Result<JsonResponse<Json>> {
    sweep().await;
    let directory = format!("{WAITING}/{}", hours_now());
    let mut files = Vec::new();
    for file in &form.files {
        let path = file.store(&directory).await?;
        let waiting = Waiting {
            path,
            name: file.client_name().to_owned(),
            size: file.size(),
            content_type: file.content_type().map(str::to_owned),
            session: Some(session.id()),
        };
        let token = laravel::crypt::encrypt(&waiting)?;
        files.push(Upload { token, name: waiting.name, size: waiting.size, content_type: waiting.content_type });
    }
    Ok(JsonResponse(json!({ "files": files })))
}

impl Upload {
    /// The server's record of the file, if this server made the token for this session.
    fn waiting(&self) -> Result<Waiting, ServerError> {
        let waiting: Waiting =
            laravel::crypt::decrypt(&self.token).map_err(|_| ServerError::new(422, "That isn't an upload this server made."))?;
        // The calling request's session: over the socket, the handshake's.
        let session = CURRENT
            .try_with(|current| current.parts.extensions.get::<laravel::session::Session>().map(laravel::session::Session::id))
            .ok()
            .flatten();
        if waiting.session.is_none() || waiting.session != session {
            return Err(ServerError::new(422, "That upload was made in another session."));
        }
        Ok(waiting)
    }

    /// The file's size in bytes, from the server's record of it.
    pub fn verified_size(&self) -> Result<u64, ServerError> {
        Ok(self.waiting()?.size)
    }

    /// The file's type from its first bytes, such as `image/png`, from the server's record.
    pub fn verified_content_type(&self) -> Result<Option<String>, ServerError> {
        Ok(self.waiting()?.content_type)
    }

    /// Reads the whole file into memory, whatever its size: the upload route has limited that.
    pub async fn bytes(&self) -> Result<Vec<u8>, ServerError> {
        Ok(laravel::storage::get_with_limit(&self.waiting()?.path, u64::MAX).await?.to_vec())
    }

    /// Moves the file into `directory` on the default disk, under the random name it waited
    /// under, and returns its new path.
    pub async fn store(&self, directory: &str) -> Result<String, ServerError> {
        let waiting = self.waiting()?;
        let name = waiting.path.rsplit('/').next().unwrap_or(&waiting.path).to_owned();
        self.store_as(directory, &name).await
    }

    /// Moves the file to `directory/name` on the default disk, and returns that path.
    pub async fn store_as(&self, directory: &str, name: &str) -> Result<String, ServerError> {
        let path = format!("{}/{name}", directory.trim_end_matches('/'));
        laravel::storage::move_to(&self.waiting()?.path, &path).await?;
        Ok(path)
    }
}

// ---- Components on the server ------------------------------------------------------------------

/// Mounts a component from its props and the page's query string.
type Mounter = fn(Json, Option<String>) -> Pin<Box<dyn Future<Output = Result<Json, ServerError>> + Send>>;

/// A component type, registered by `#[derive(Component)]`.
pub struct Kind {
    pub name: &'static str,
    pub template: &'static str,
    render: fn(&Json, &str) -> Result<String, String>,
    mount: Mounter,
}

impl Kind {
    pub const fn of<C: Component>() -> Self {
        Self { name: C::NAME, template: C::TEMPLATE, render: render_child::<C>, mount: |props, query| Box::pin(mount_state::<C>(props, query)) }
    }
}

inventory::collect!(Kind);

static KINDS: LazyLock<HashMap<&'static str, &'static Kind>> = LazyLock::new(|| inventory::iter::<Kind>().map(|k| (k.name, k)).collect());

/// Every registered component's template: each thread's template environment starts with them.
pub(crate) fn templates() -> impl Iterator<Item = (&'static str, &'static str)> {
    inventory::iter::<Kind>().map(|k| (k.name, k.template))
}

thread_local! {
    /// Children rendered so far in each template being rendered, innermost last: what a child
    /// without a `key` is numbered by, as the browser numbers it.
    static COUNTS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

struct Counting;

impl Counting {
    fn start() -> Self {
        COUNTS.with(|c| c.borrow_mut().push(0));
        Self
    }
}

impl Drop for Counting {
    fn drop(&mut self) {
        COUNTS.with(|c| c.borrow_mut().pop());
    }
}

/// A `component(...)` call while rendering on the server: the child, rendered as it starts (its
/// `mount` hook doesn't run: a template can't wait), or a placeholder for a lazy one.
pub(crate) fn child(child: Child) -> Result<String, String> {
    let kind = KINDS.get(child.name.as_str()).ok_or_else(|| format!("`{}` isn't a component this app has", child.name))?;
    let key = child.key.unwrap_or_else(|| {
        let index = COUNTS.with(|c| {
            c.borrow_mut().last_mut().map(|n| {
                *n += 1;
                *n
            })
        });
        format!("#{}", index.unwrap_or(0))
    });
    if child.lazy {
        return Ok(format!(
            r#"<div u-lazy="{}" u-props="{}" u-child="{}">{}</div>"#,
            escape(kind.name),
            escape(&child.props.to_string()),
            escape(&key),
            child.placeholder.as_deref().unwrap_or_default(),
        ));
    }
    (kind.render)(&child.props, &key)
}

fn render_child<C: Component>(props: &Json, key: &str) -> Result<String, String> {
    let component: C = serde_json::from_value(with_props::<C>(props)?).map_err(|e| format!("{} can't take those props: {e}", C::NAME))?;
    html::<C>(&component, &format!(r#" u-child="{}""#, escape(key)))
}

/// The component's HTML for the page: its template, with the state it starts from.
fn html<C: Component>(component: &C, extra: &str) -> Result<String, String> {
    let rendered = {
        let _counting = Counting::start();
        render_template(component, &Default::default())?
    };
    let state = serde_json::to_string(component).map_err(|e| e.to_string())?;
    let attributes = format!(r#"{} u-data="{}"{extra}"#, root_attributes::<C>(), escape(&state));
    with_root_attributes(&rendered, &attributes)
        .map(|(html, _)| html)
        .ok_or_else(|| format!("{}'s template needs one root element", C::NAME))
}

/// The state a component starts with: its `Default`, the props, its `#[url]` fields from the
/// query string, then its `mount` hook.
async fn mount_state<C: Component>(props: Json, query: Option<String>) -> Result<Json, ServerError> {
    let mut state = with_props::<C>(&props).map_err(|e| ServerError::new(500, e))?;
    for (key, value) in form_urlencoded::parse(query.unwrap_or_default().trim_start_matches('?').as_bytes()) {
        if !C::URL.contains(&key.as_ref()) {
            continue;
        }
        // The first reading of the text that the field takes: a string, a number, a bool, or
        // JSON (a list or a map). One that doesn't fit, such as `?page=abc`, keeps the default.
        let readings = [
            Some(Json::String(value.clone().into_owned())),
            value.parse::<i64>().map(Json::from).ok(),
            value.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Json::Number),
            Some(Json::Bool(value == "1" || value == "true")),
            serde_json::from_str(&value).ok(),
        ];
        for reading in readings.into_iter().flatten() {
            let mut tried = state.clone();
            tried[key.as_ref()] = reading;
            if serde_json::from_value::<C>(tried.clone()).is_ok() {
                state = tried;
                break;
            }
        }
    }
    let mut component: C = serde_json::from_value(state).map_err(|e| ServerError::new(500, format!("{} can't take those props: {e}", C::NAME)))?;
    component.__mount().await?;
    serde_json::to_value(&component).map_err(|e| ServerError::new(500, e.to_string()))
}

/// The built-in server function a lazy child calls: `[name, props, query]` → its state, where
/// `query` is the page's query string, for `#[url]` fields. Lazy children can appear wherever a
/// template puts them, in the browser too, so this mounts any component with the props it's
/// sent: like a `#[server]` function, a `mount` hook is a public endpoint and checks its input.
async fn mount_lazy(args: Vec<Json>) -> Result<Json, ServerError> {
    let name = args.first().and_then(Json::as_str).unwrap_or_default();
    let kind = KINDS.get(name).ok_or_else(|| ServerError::new(404, format!("`{name}` isn't a component this app has")))?;
    let props = args.get(1).cloned().unwrap_or(Json::Null);
    let query = args.get(2).and_then(Json::as_str).map(str::to_owned);
    (kind.mount)(props, query).await
}

/// Renders a component as it is, for the first page load. Pass it to your view with `with_html`.
/// Its `mount` hook doesn't run: use [`mount`] for that.
pub fn render<C: Component>(component: &C) -> laravel::Result<Html> {
    html(component, "").map(Html::raw).map_err(|e| laravel::abort_with(500, e))
}

/// Mounts a component for the first page load: its `Default`, `props` over it, its `#[url]`
/// fields from the query string, then its `mount` hook, which may load data.
///
/// ```ignore
/// let todos = unscripted_ui::mount::<Todos>(&request, json!({ "list": 3 })).await?;
/// Ok(view("home", ()).with_html("todos", todos))
/// ```
pub async fn mount<C: Component>(request: &Request, props: impl Serialize) -> laravel::Result<Html> {
    let props = serde_json::to_value(props).map_err(|e| laravel::abort_with(500, e.to_string()))?;
    let mut http = axum::http::Request::new(());
    *http.uri_mut() = request.uri().clone();
    for name in ["cookie", "user-agent", "accept-language", "host"] {
        if let Some(value) = request.header(name).and_then(|v| v.parse().ok()) {
            http.headers_mut().insert(name, value);
        }
    }
    let (parts, ()) = http.into_parts();
    let parts = Arc::new(parts);
    let current = Current { parts: parts.clone(), socket: None, streams: None, effects: Default::default() };
    let effects = current.effects.clone();
    let query = parts.uri.query().map(str::to_owned);
    let state = CURRENT.scope(current, mount_state::<C>(props, query)).await.map_err(|e| laravel::abort_with(e.status, e.message))?;
    if !effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_empty() {
        tracing::warn!("{}'s mount hook dispatched or redirected on the first render, which has no page to do it yet; it was ignored", C::NAME);
    }
    let component: C = serde_json::from_value(state).map_err(|e| laravel::abort_with(500, e.to_string()))?;
    render(&component)
}

/// A route handler that renders the component as the whole page, in its layout
/// (`#[component(layout = "...")]`, `layouts.app` unless given), which outputs it with
/// `{{ slot }}`.
///
/// ```ignore
/// route.get("/search", unscripted_ui::page::<Search>);
/// ```
pub async fn page<C: Component>(request: Request) -> laravel::Result<View> {
    let html = mount::<C>(&request, Json::Null).await?;
    Ok(view(C::LAYOUT, ()).with_html("slot", html))
}

/// Runs `future` as a server function would run, with a plain `GET /` as its request: for
/// `testing`, which runs actions and the server functions they call without a page. Returns what
/// they asked the page to do too.
pub(crate) async fn as_call<T>(future: impl Future<Output = T>) -> (T, Recorded) {
    let (parts, ()) = axum::http::Request::new(()).into_parts();
    let current = Current { parts: Arc::new(parts), socket: None, streams: None, effects: Default::default() };
    let effects = current.effects.clone();
    let output = CURRENT.scope(current, future).await;
    let recorded = std::mem::take(&mut *effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
    (output, recorded)
}

// ---- What a call asks the page to do ---------------------------------------------------------------

/// What a `#[server]` function (or, in `testing`, an action) asked the page to do while it ran:
/// collected for the call, sent with its answer, and dropped with it.
#[derive(Default, Serialize)]
pub(crate) struct Recorded {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) dispatches: Vec<Dispatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) redirect: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) navigate: Option<String>,
}

impl Recorded {
    fn is_empty(&self) -> bool {
        self.dispatches.is_empty() && self.redirect.is_none() && self.navigate.is_none()
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Dispatch {
    pub(crate) name: String,
    pub(crate) payload: Json,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) to: Option<String>,
}

/// Adds to what the current call asks of the page; outside a call there's no page to ask.
fn record(what: &str, change: impl FnOnce(&mut Recorded)) {
    let recorded = CURRENT.try_with(|current| change(&mut current.effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner)));
    if recorded.is_err() {
        tracing::warn!("unscripted_ui::{what} works only inside a #[server] function; this call did nothing");
    }
}

/// Dispatches an event to the components on the page listening with `#[on("name")]`, and to the
/// page as a `window` `CustomEvent`, once the server function's answer reaches the page.
pub fn dispatch(name: &str, payload: impl Serialize) {
    let payload = serde_json::to_value(payload).unwrap_or(Json::Null);
    record("dispatch", |r| r.dispatches.push(Dispatch { name: name.to_owned(), payload, to: None }));
}

/// [`dispatch`] to components of type `C` only.
pub fn dispatch_to<C: Component>(name: &str, payload: impl Serialize) {
    let payload = serde_json::to_value(payload).unwrap_or(Json::Null);
    record("dispatch_to", |r| r.dispatches.push(Dispatch { name: name.to_owned(), payload, to: Some(C::NAME.to_owned()) }));
}

/// Sends the browser to `url`, with a full page load, once the server function's answer reaches
/// the page.
pub fn redirect(url: &str) {
    record("redirect", |r| {
        r.redirect = Some(url.to_owned());
        r.navigate = None;
    });
}

/// Goes to `url` as `u-navigate` would, without reloading the page, once the server function's
/// answer reaches the page.
pub fn navigate(url: &str) {
    record("navigate", |r| {
        r.navigate = Some(url.to_owned());
        r.redirect = None;
    });
}
