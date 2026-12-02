//! The browser's side: the components on the page, run as WebAssembly by @mtjncn/runtime.
//!
//! `ui.js` does what touches the page: it reads `u-*` attributes, morphs in what this renders,
//! and owns the socket (the runtime can't construct a `WebSocket`). It sends this messages
//! (`call`, `set`, `event`, `reply`, `push`, `online`, `offline`) through one callback, and this
//! calls `Unscripted.render`, `.busy`, `.call`, `.subscribe` and `.event` on it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value as Json, json};
use unscripted::{Object, Value, callback, window};

use crate::{Actions, Component, Listener, ServerError, render_template, topic, with_root_attributes};

pub type LocalFuture<T> = Pin<Box<dyn Future<Output = T>>>;

/// A component type the page may hold.
pub struct Kind {
    name: &'static str,
    mount: fn(Json) -> Result<Rc<dyn Mounted>, String>,
}

/// A component type, for [`start!`](crate::start).
pub fn kind<C: Component>() -> Kind {
    Kind {
        name: C::NAME,
        mount: |data| {
            let component: C = if data.is_null() { C::default() } else { serde_json::from_value(data).map_err(|e| e.to_string())? };
            Ok(Rc::new(Holder(Rc::new(RefCell::new(component)))))
        },
    }
}

/// A mounted component, whatever its type.
pub trait Mounted {
    /// Starts an action. `None` while another of this component's actions is running.
    fn dispatch(&self, method: String, args: Vec<Json>) -> Option<LocalFuture<Result<(), ServerError>>>;
    fn set(&self, path: &str, value: Json) -> Result<(), String>;
    fn render(&self, id: &str, errors: &BTreeMap<String, Vec<String>>) -> Result<String, String>;
    fn state(&self) -> Json;
    fn listeners(&self) -> &'static [Listener];
}

struct Holder<C>(Rc<RefCell<C>>);

impl<C: Component> Mounted for Holder<C> {
    fn dispatch(&self, method: String, args: Vec<Json>) -> Option<LocalFuture<Result<(), ServerError>>> {
        if self.0.try_borrow_mut().is_err() {
            return None;
        }
        Some(C::__dispatch(self.0.clone(), method, args))
    }

    fn set(&self, path: &str, value: Json) -> Result<(), String> {
        let mut component = self.0.try_borrow_mut().map_err(|_| "busy".to_owned())?;
        let mut state = serde_json::to_value(&*component).map_err(|e| e.to_string())?;
        set_path(&mut state, path, value);
        *component = serde_json::from_value(state).map_err(|e| format!("`{path}` can't take that value: {e}"))?;
        Ok(())
    }

    fn render(&self, id: &str, errors: &BTreeMap<String, Vec<String>>) -> Result<String, String> {
        let component = self.0.try_borrow().map_err(|_| "busy".to_owned())?;
        let html = render_template(&*component, errors)?;
        with_root_attributes(&html, &format!(r#" u-component="{}" u-id="{id}""#, C::NAME))
            .ok_or_else(|| format!("{}'s template needs one root element", C::NAME))
    }

    fn state(&self) -> Json {
        self.0.try_borrow().ok().and_then(|c| serde_json::to_value(&*c).ok()).unwrap_or(Json::Null)
    }

    fn listeners(&self) -> &'static [Listener] {
        <C as Actions>::LISTENERS
    }
}

/// Sets a dotted path, such as `form.title` or `items.0.name`, in a JSON value.
fn set_path(target: &mut Json, path: &str, value: Json) {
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

// ---- The page's components ----------------------------------------------------------------

enum Event {
    Call(String, Vec<Json>),
    Set(String, Json),
}

/// A component on the page: its element's `u-id`, and what's waiting for it.
struct Instance {
    id: String,
    name: &'static str,
    component: Rc<dyn Mounted>,
    queue: RefCell<VecDeque<Event>>,
    running: Cell<bool>,
    errors: RefCell<BTreeMap<String, Vec<String>>>,
    /// The state as it last rendered. While an action runs, it holds the component, so this is
    /// what topics are worked out from.
    state: RefCell<Json>,
    /// How many `u-model` changes have been applied, so ui.js knows when a focused input is safe
    /// to update: when there are none it sent that this hasn't applied yet.
    sets: Cell<u64>,
}

thread_local! {
    static KINDS: RefCell<Vec<Kind>> = const { RefCell::new(Vec::new()) };
    static INSTANCES: RefCell<Vec<Rc<Instance>>> = const { RefCell::new(Vec::new()) };
    static TOPICS: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

fn ui() -> Object {
    window().object("Unscripted").expect("ui.js isn't on the page: load it before the component's .wasm")
}

fn console_error(text: impl std::fmt::Display) {
    let _ = unscripted::console().call("error", &[format!("[unscripted] {text}").into()]);
}

/// Starts the page's components: [`start!`](crate::start) calls this.
pub fn start(kinds: Vec<Kind>) {
    KINDS.with(|k| *k.borrow_mut() = kinds);
    let handler = callback(|args| heard(&args.first().map(Value::to_text).unwrap_or_default()));
    let roots = ui().call("boot", &[handler]).map(|v| v.to_text()).unwrap_or_default();
    mount(&roots);
}

/// Mounts components on the page: `[{"id", "component", "data"}]`.
fn mount(roots: &str) {
    let roots: Vec<Json> = serde_json::from_str(roots).unwrap_or_default();
    for root in roots {
        let (Some(id), Some(name)) = (root["id"].as_str(), root["component"].as_str()) else { continue };
        let found = KINDS.with(|k| k.borrow().iter().find(|kind| kind.name == name).map(|kind| (kind.name, kind.mount)));
        let Some((name, mount)) = found else {
            console_error(format!("this page's .wasm has no component called `{name}`: add it to start!"));
            continue;
        };
        match mount(root["data"].clone()) {
            Ok(component) => {
                let instance = Rc::new(Instance {
                    id: id.to_owned(),
                    name,
                    component,
                    queue: RefCell::new(VecDeque::new()),
                    running: Cell::new(false),
                    errors: RefCell::new(BTreeMap::new()),
                    state: RefCell::new(Json::Null),
                    sets: Cell::new(0),
                });
                INSTANCES.with(|i| i.borrow_mut().push(instance.clone()));
                render(&instance);
            }
            Err(error) => console_error(format!("`{name}` can't take its state: {error}")),
        }
    }
    subscribe();
}

fn find(id: &str) -> Option<Rc<Instance>> {
    INSTANCES.with(|i| i.borrow().iter().find(|instance| instance.id == id).cloned())
}

/// A message from ui.js.
fn heard(text: &str) {
    let Ok(message) = serde_json::from_str::<Json>(text) else { return };
    let root = message["root"].as_str().unwrap_or_default();
    match message["kind"].as_str().unwrap_or_default() {
        "call" => {
            if let Some(instance) = find(root) {
                let args = message["args"].as_array().cloned().unwrap_or_default();
                enqueue(&instance, Event::Call(message["method"].as_str().unwrap_or_default().to_owned(), args));
            }
        }
        "set" => {
            if let Some(instance) = find(root) {
                enqueue(&instance, Event::Set(message["path"].as_str().unwrap_or_default().to_owned(), message["value"].clone()));
            }
        }
        "event" => deliver(message["name"].as_str().unwrap_or_default(), message["payload"].clone(), message["to"].as_str()),
        "reply" => settle(message["id"].as_u64().unwrap_or_default(), &message),
        "push" => {
            let topic_name = message["topic"].as_str().unwrap_or_default().to_owned();
            for (instance, listener) in listening("push", |pattern, state| topic(pattern, state) == topic_name) {
                enqueue(&instance, Event::Call(listener.method.to_owned(), vec![message["data"].clone()]));
            }
        }
        state @ ("online" | "offline") => deliver(state, Json::Null, None),
        "mount" => mount(&message["roots"].to_string()),
        _ => {}
    }
}

/// The instances with a listener of `kind` whose topic matches, and that listener.
fn listening(kind: &str, matches: impl Fn(&str, &Json) -> bool) -> Vec<(Rc<Instance>, &'static Listener)> {
    let instances = INSTANCES.with(|i| i.borrow().clone());
    let mut found = Vec::new();
    for instance in instances {
        let state = instance.state.borrow().clone();
        for listener in instance.component.listeners() {
            if listener.kind == kind && matches(listener.topic, &state) {
                found.push((instance.clone(), listener));
            }
        }
    }
    found
}

/// Sends an event to every listening component on the page (only those named `to`, if set),
/// and to the page as a `window` `CustomEvent`.
fn deliver(name: &str, payload: Json, to: Option<&str>) {
    let _ = ui().call("event", &[name.into(), payload.to_string().into()]);
    for (instance, listener) in listening("event", |pattern, _| pattern == name) {
        if to.is_some_and(|to| instance.name != to) {
            continue;
        }
        let args = if payload.is_null() { vec![] } else { vec![payload.clone()] };
        enqueue(&instance, Event::Call(listener.method.to_owned(), args));
    }
}

/// Dispatches an event from an action: every component on the page that listens with
/// `#[on("name")]` runs that action with `payload`, and the page gets a `window` `CustomEvent`.
pub fn dispatch(name: &str, payload: impl Serialize) {
    deliver(name, serde_json::to_value(payload).unwrap_or(Json::Null), None);
}

fn enqueue(instance: &Rc<Instance>, event: Event) {
    instance.queue.borrow_mut().push_back(event);
    pump(instance);
}

/// Runs what's waiting for the component, in order. An action that waits on the server holds
/// the component; what comes meanwhile runs after it.
fn pump(instance: &Rc<Instance>) {
    while !instance.running.get() {
        let Some(event) = instance.queue.borrow_mut().pop_front() else { return };
        match event {
            Event::Set(path, value) => {
                if let Err(error) = instance.component.set(&path, value) {
                    console_error(error);
                }
                instance.sets.set(instance.sets.get() + 1);
                render(instance);
            }
            Event::Call(method, _) if method == "$refresh" => render(instance),
            Event::Call(method, args) => {
                // `running` keeps a second action from starting while one holds the component.
                let Some(action) = instance.component.dispatch(method.clone(), args) else {
                    console_error(format!("{method}: the component is busy"));
                    continue;
                };
                instance.running.set(true);
                let _ = ui().call("busy", &[instance.id.as_str().into(), method.as_str().into(), true.into()]);
                let instance = instance.clone();
                spawn(async move {
                    let result = action.await;
                    instance.running.set(false);
                    let _ = ui().call("busy", &[instance.id.as_str().into(), method.as_str().into(), false.into()]);
                    match result {
                        Ok(()) => instance.errors.borrow_mut().clear(),
                        Err(error) if !error.errors.is_empty() => *instance.errors.borrow_mut() = error.errors,
                        Err(error) => {
                            instance.errors.borrow_mut().clear();
                            console_error(format!("{method}: {error}"));
                        }
                    }
                    render(&instance);
                    pump(&instance);
                });
            }
        }
    }
}

/// Renders the component and morphs it in. The topics the page listens to may change with it.
fn render(instance: &Instance) {
    let errors = instance.errors.borrow().clone();
    match instance.component.render(&instance.id, &errors) {
        Ok(html) => {
            let state = instance.component.state();
            let json = state.to_string();
            *instance.state.borrow_mut() = state;
            let sets = instance.sets.get() as f64;
            let _ = ui().call("render", &[instance.id.as_str().into(), html.into(), json.into(), sets.into()]);
        }
        Err(error) => console_error(error),
    }
    subscribe();
}

/// Tells ui.js which topics the page's components listen to, when they change.
fn subscribe() {
    let mut wanted = HashSet::new();
    let instances = INSTANCES.with(|i| i.borrow().clone());
    for instance in instances {
        let state = instance.state.borrow().clone();
        for listener in instance.component.listeners().iter().filter(|l| l.kind == "push") {
            wanted.insert(topic(listener.topic, &state));
        }
    }
    let changed = TOPICS.with(|t| {
        let changed = *t.borrow() != wanted;
        *t.borrow_mut() = wanted.clone();
        changed
    });
    if changed {
        let _ = ui().call("subscribe", &[json!(wanted.into_iter().collect::<Vec<_>>()).to_string().into()]);
    }
}

// ---- Server calls --------------------------------------------------------------------------------

struct Reply {
    value: Option<Result<Json, ServerError>>,
    waker: Option<Waker>,
}

thread_local! {
    static PENDING: RefCell<HashMap<u64, Rc<RefCell<Reply>>>> = RefCell::new(HashMap::new());
    static NEXT_CALL: Cell<u64> = const { Cell::new(1) };
}

/// Calls a `#[server]` function: `#[server]` writes this in the browser build.
pub async fn call<T: DeserializeOwned>(name: &str, args: Vec<Json>) -> Result<T, ServerError> {
    let id = NEXT_CALL.with(|n| n.replace(n.get() + 1));
    let reply = Rc::new(RefCell::new(Reply { value: None, waker: None }));
    PENDING.with(|p| p.borrow_mut().insert(id, reply.clone()));
    let message = json!({ "id": id, "call": name, "args": args }).to_string();
    if ui().call("call", &[message.into()]).is_err() {
        PENDING.with(|p| p.borrow_mut().remove(&id));
        return Err(ServerError::new(0, "ui.js couldn't send the call"));
    }
    let value = Answer(reply).await?;
    serde_json::from_value(value).map_err(|e| ServerError::new(500, format!("`{name}`'s answer doesn't fit: {e}")))
}

struct Answer(Rc<RefCell<Reply>>);

impl Future for Answer {
    type Output = Result<Json, ServerError>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut reply = self.0.borrow_mut();
        match reply.value.take() {
            Some(value) => Poll::Ready(value),
            None => {
                reply.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

fn settle(id: u64, message: &Json) {
    let Some(reply) = PENDING.with(|p| p.borrow_mut().remove(&id)) else { return };
    let value = match message.get("err") {
        Some(error) => Err(serde_json::from_value(error.clone()).unwrap_or_else(|_| ServerError::new(500, error.to_string()))),
        None => Ok(message.get("ok").cloned().unwrap_or(Json::Null)),
    };
    let waker = {
        let mut reply = reply.borrow_mut();
        reply.value = Some(value);
        reply.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

// ---- A single-threaded executor ---------------------------------------------------------------

type Task = LocalFuture<()>;

enum Slot {
    Empty,
    Waiting(Task),
    /// Being polled: its future is out of the slot, but the slot isn't free.
    Running,
}

thread_local! {
    static TASKS: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
    /// Tasks woken while they were being polled: polled again straight after.
    static AGAIN: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

fn spawn(future: impl Future<Output = ()> + 'static) {
    let id = TASKS.with(|tasks| {
        let mut tasks = tasks.borrow_mut();
        let id = tasks.iter().position(|slot| matches!(slot, Slot::Empty)).unwrap_or_else(|| {
            tasks.push(Slot::Empty);
            tasks.len() - 1
        });
        tasks[id] = Slot::Waiting(Box::pin(future));
        id
    });
    run(id);
}

fn run(id: usize) {
    loop {
        let task = TASKS.with(|tasks| {
            let mut tasks = tasks.borrow_mut();
            match std::mem::replace(&mut tasks[id], Slot::Running) {
                Slot::Waiting(task) => Some(task),
                // Woken while it's being polled: poll it again when that's done.
                Slot::Running => {
                    AGAIN.with(|a| a.borrow_mut().insert(id));
                    None
                }
                Slot::Empty => {
                    tasks[id] = Slot::Empty;
                    None
                }
            }
        });
        let Some(mut task) = task else { return };
        let waker = waker(id);
        let done = task.as_mut().poll(&mut Context::from_waker(&waker)).is_ready();
        TASKS.with(|tasks| tasks.borrow_mut()[id] = if done { Slot::Empty } else { Slot::Waiting(task) });
        if done || !AGAIN.with(|a| a.borrow_mut().remove(&id)) {
            return;
        }
    }
}

fn waker(id: usize) -> Waker {
    const VTABLE: RawWakerVTable = RawWakerVTable::new(
        |data| RawWaker::new(data, &VTABLE),
        |data| run(data as usize),
        |data| run(data as usize),
        |_| {},
    );
    // SAFETY: the data is a task index, not a pointer; the vtable never dereferences it.
    unsafe { Waker::from_raw(RawWaker::new(id as *const (), &VTABLE)) }
}
