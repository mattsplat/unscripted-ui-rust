//! The browser's side: the components on the page, run as WebAssembly by @mtjncn/runtime.
//!
//! `ui.js` does what touches the page: it reads `u-*` attributes, morphs in what this renders,
//! and talks to the server (POSTs and polling, or the socket). It sends this messages through one
//! callback (`call`, `set`, `event`, `reply`, `push`, `changed`, `lazy`, `page`, `online`,
//! `offline`), and this calls `Unscripted.render`, `.busy`, `.call`, `.subscribe`, `.event`,
//! `.redirect`, `.navigate` and `.failed` on it.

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

use crate::__private::LocalFuture;
use crate::{Actions, Child, Component, Listener, ServerError, escape, render_template, root_attributes, topic, with_props, with_root_attributes};

type Mount = fn(Json) -> Result<Rc<dyn Mounted>, String>;
type Defaults = fn(&Json) -> Result<Json, String>;

/// A component type the page may hold.
pub struct Kind {
    name: &'static str,
    template: &'static str,
    reactive: &'static [&'static str],
    mount: Mount,
    defaults: Defaults,
}

/// A component type, for [`start!`](crate::start).
pub fn kind<C: Component>() -> Kind {
    Kind {
        name: C::NAME,
        template: C::TEMPLATE,
        reactive: C::REACTIVE,
        mount: |state| {
            let component: C = if state.is_null() { C::default() } else { serde_json::from_value(state).map_err(|e| e.to_string())? };
            Ok(Rc::new(Holder(Rc::new(RefCell::new(component)))))
        },
        defaults: with_props::<C>,
    }
}

/// A mounted component, whatever its type.
pub trait Mounted {
    /// Starts an action. `None` while another of this component's actions is running.
    fn dispatch(&self, method: String, args: Vec<Json>) -> Option<LocalFuture<Result<(), ServerError>>>;
    fn set(&self, path: &str, value: Json) -> Result<(), String>;
    /// Its HTML, and its root element's tag.
    fn render(&self, id: &str, errors: &BTreeMap<String, Vec<String>>) -> Result<(String, String), String>;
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
        crate::set_path(&mut state, path, value);
        *component = serde_json::from_value(state).map_err(|e| format!("`{path}` can't take that value: {e}"))?;
        Ok(())
    }

    fn render(&self, id: &str, errors: &BTreeMap<String, Vec<String>>) -> Result<(String, String), String> {
        let component = self.0.try_borrow().map_err(|_| "busy".to_owned())?;
        let html = render_template(&*component, errors)?;
        with_root_attributes(&html, &format!(r#"{} u-id="{id}""#, root_attributes::<C>()))
            .ok_or_else(|| format!("{}'s template needs one root element", C::NAME))
    }

    fn state(&self) -> Json {
        self.0.try_borrow().ok().and_then(|c| serde_json::to_value(&*c).ok()).unwrap_or(Json::Null)
    }

    fn listeners(&self) -> &'static [Listener] {
        <C as Actions>::LISTENERS
    }
}

// ---- The page's components ----------------------------------------------------------------

enum Event {
    Call(String, Vec<Json>),
    Set(String, Json),
    /// A parent's new `#[reactive]` props.
    Props(Vec<(String, Json)>),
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
    /// what topics and reactive props are compared with.
    state: RefCell<Json>,
    /// How many `u-model` changes have been applied: ui.js updates a focused input only when
    /// none it sent are still waiting.
    sets: Cell<u64>,
    /// The tag of its root element, for the placeholder its parent leaves.
    tag: RefCell<String>,
    /// Its children, by key.
    children: RefCell<HashMap<String, String>>,
}

thread_local! {
    static KINDS: RefCell<Vec<Kind>> = const { RefCell::new(Vec::new()) };
    static INSTANCES: RefCell<Vec<Rc<Instance>>> = const { RefCell::new(Vec::new()) };
    static TOPICS: RefCell<String> = const { RefCell::new(String::new()) };
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    /// The instance whose action is being polled: the root its server calls are for.
    static CURRENT_ROOT: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn ui() -> Object {
    window().object("Unscripted").expect("ui.js isn't on the page: load it before the component's .wasm")
}

fn console_error(text: impl std::fmt::Display) {
    let _ = unscripted::console().call("error", &[format!("[unscripted] {text}").into()]);
}

/// Starts the page's components: [`start!`](crate::start) calls this.
pub fn start(kinds: Vec<Kind>) {
    crate::preload(kinds.iter().map(|k| (k.name, k.template)));
    KINDS.with(|k| *k.borrow_mut() = kinds);
    let handler = callback(|args| heard(&args.first().map(Value::to_text).unwrap_or_default()));
    let roots = ui().call("boot", &[handler]).map(|v| v.to_text()).unwrap_or_default();
    mount_roots(&roots);
}

fn kind_named(name: &str) -> Option<(&'static str, Mount, Defaults, &'static [&'static str])> {
    KINDS.with(|k| k.borrow().iter().find(|kind| kind.name == name).map(|kind| (kind.name, kind.mount, kind.defaults, kind.reactive)))
}

fn new_instance(id: String, name: &'static str, component: Rc<dyn Mounted>, parent: Option<String>, key: Option<String>) -> Rc<Instance> {
    let state = component.state();
    let instance = Rc::new(Instance {
        id: id.clone(),
        name,
        component,
        queue: RefCell::new(VecDeque::new()),
        running: Cell::new(false),
        errors: RefCell::new(BTreeMap::new()),
        state: RefCell::new(state),
        sets: Cell::new(0),
        tag: RefCell::new("div".into()),
        children: RefCell::new(HashMap::new()),
    });
    if let (Some(parent), Some(key)) = (parent.and_then(|p| find(&p)), key) {
        parent.children.borrow_mut().insert(key, id);
    }
    INSTANCES.with(|i| i.borrow_mut().push(instance.clone()));
    instance
}

/// Mounts the page's components, parents first: `[{"id", "component", "data", "parent", "key", "tag"}]`.
fn mount_roots(roots: &str) {
    let roots: Vec<Json> = serde_json::from_str(roots).unwrap_or_default();
    let mut mounted = Vec::new();
    for root in &roots {
        let (Some(id), Some(name)) = (root["id"].as_str(), root["component"].as_str()) else { continue };
        let Some((name, mount, ..)) = kind_named(name) else {
            console_error(format!("this page's .wasm has no component called `{name}`: add it to start!"));
            continue;
        };
        match mount(root["data"].clone()) {
            Ok(component) => {
                let parent = root["parent"].as_str().map(str::to_owned);
                let key = root["key"].as_str().map(str::to_owned);
                let instance = new_instance(id.to_owned(), name, component, parent, key);
                *instance.tag.borrow_mut() = root["tag"].as_str().unwrap_or("div").to_owned();
                mounted.push(instance);
            }
            Err(error) => console_error(format!("`{name}` can't take its state: {error}")),
        }
    }
    for instance in mounted {
        render(&instance);
    }
    subscribe();
}

fn find(id: &str) -> Option<Rc<Instance>> {
    INSTANCES.with(|i| i.borrow().iter().find(|instance| instance.id == id).cloned())
}

/// Forgets a component and its children: its element has gone from the page.
fn drop_instance(id: &str) {
    let Some(instance) = find(id) else { return };
    let children: Vec<String> = instance.children.borrow().values().cloned().collect();
    for child in children {
        drop_instance(&child);
    }
    INSTANCES.with(|i| i.borrow_mut().retain(|other| other.id != id));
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
        // From the page's own JS (`Unscripted.dispatch`), it isn't fired back on `window`.
        "event" => deliver(message["name"].as_str().unwrap_or_default(), message["payload"].clone(), message["to"].as_str(), message["from"] != "page"),
        "reply" => settle(message["id"].as_u64().unwrap_or_default(), &message),
        "push" => {
            let topic_name = message["topic"].as_str().unwrap_or_default().to_owned();
            for (instance, listener) in listening("push", |pattern, state| topic(pattern, state) == topic_name) {
                enqueue(&instance, Event::Call(listener.method.to_owned(), vec![message["data"].clone()]));
            }
        }
        "changed" => {
            let topic_name = message["topic"].as_str().unwrap_or_default().to_owned();
            for (instance, listener) in listening("changed", |pattern, state| topic(pattern, state) == topic_name) {
                enqueue(&instance, Event::Call(listener.method.to_owned(), vec![]));
            }
        }
        "lazy" => lazy(&message),
        "page" => {
            // Components carried over in a `u-persist` element keep running; the rest have gone.
            let kept: HashSet<&str> = message["kept"].as_array().into_iter().flatten().filter_map(Json::as_str).collect();
            INSTANCES.with(|i| i.borrow_mut().retain(|instance| kept.contains(instance.id.as_str())));
            mount_roots(&message["roots"].to_string());
        }
        // Not echoed to `window`: the browser fires its own `online` and `offline` there, which
        // ui.js listens to.
        state @ ("online" | "offline") => deliver(state, Json::Null, None, false),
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
/// and, with `echo`, to the page as a `window` `CustomEvent`.
fn deliver(name: &str, payload: Json, to: Option<&str>, echo: bool) {
    if echo {
        let _ = ui().call("event", &[name.into(), payload.to_string().into()]);
    }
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
    deliver(name, serde_json::to_value(payload).unwrap_or(Json::Null), None, true);
}

/// [`dispatch`] to components of type `C` only.
pub fn dispatch_to<C: Component>(name: &str, payload: impl Serialize) {
    deliver(name, serde_json::to_value(payload).unwrap_or(Json::Null), Some(C::NAME), true);
}

/// Sends the browser to `url`.
pub fn redirect(url: &str) {
    let _ = ui().call("redirect", &[url.into()]);
}

/// Goes to `url` without reloading the page, as `u-navigate` does.
pub fn navigate(url: &str) {
    let _ = ui().call("navigate", &[url.into()]);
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
                // The user is fixing this field: its own errors go, the others' stay.
                crate::clear_errors(&mut instance.errors.borrow_mut(), &path);
                // The `updated` hook, if the component has one, with the whole path. The
                // component renders once, after it.
                instance.queue.borrow_mut().push_front(Event::Call("$updated".into(), vec![path.into()]));
            }
            Event::Props(props) => {
                for (field, value) in props {
                    if let Err(error) = instance.component.set(&field, value) {
                        console_error(error);
                    }
                }
                render(instance);
            }
            Event::Call(method, _) if method == "$refresh" => render(instance),
            Event::Call(method, args) => {
                let hook = method == "$updated";
                // What `u-loading` names: the action, or for the `updated` hook, the top-level
                // field (as ui.js names it when it shows the loading state first).
                let busy = if hook {
                    args.first().and_then(Json::as_str).unwrap_or_default().split('.').next().unwrap_or_default().to_owned()
                } else {
                    method.clone()
                };
                // `running` keeps a second action from starting while one holds the component.
                let Some(action) = instance.component.dispatch(method.clone(), args) else {
                    console_error(format!("{method}: the component is busy"));
                    continue;
                };
                instance.running.set(true);
                let _ = ui().call("busy", &[instance.id.as_str().into(), busy.as_str().into(), true.into()]);
                let instance = instance.clone();
                let root = instance.id.clone();
                spawn(Rooted {
                    root,
                    future: Box::pin(async move {
                        let result = action.await;
                        instance.running.set(false);
                        let _ = ui().call("busy", &[instance.id.as_str().into(), busy.as_str().into(), false.into()]);
                        // The `updated` hook leaves other fields' errors alone, unless it has its
                        // own to show: typing in one field mustn't wipe the server's errors on
                        // another.
                        match result {
                            Ok(()) if hook => {}
                            Ok(()) => instance.errors.borrow_mut().clear(),
                            // A component without an `updated` hook: the set just renders.
                            Err(error) if hook && error.status == 404 => {}
                            Err(error) if !error.errors.is_empty() => *instance.errors.borrow_mut() = error.errors,
                            Err(error) => {
                                if !hook {
                                    instance.errors.borrow_mut().clear();
                                }
                                if error.status >= 500 {
                                    let _ = ui().call("failed", &[f64::from(error.status).into(), error.message.as_str().into()]);
                                }
                                console_error(format!("{method}: {error}"));
                            }
                        }
                        if find(&instance.id).is_some() {
                            render(&instance);
                        }
                        pump(&instance);
                    }),
                });
            }
        }
    }
}

/// An action's future, which marks its component as the one calling while it's polled.
struct Rooted {
    root: String,
    future: LocalFuture<()>,
}

impl Future for Rooted {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let previous = CURRENT_ROOT.with(|r| r.replace(Some(self.root.clone())));
        let result = self.future.as_mut().poll(cx);
        CURRENT_ROOT.with(|r| *r.borrow_mut() = previous);
        result
    }
}

// ---- Rendering, with children ----------------------------------------------------------------

/// The children a render has met so far: keyed, as the server keys them.
struct Frame {
    parent: String,
    next: usize,
    seen: HashSet<String>,
    created: Vec<String>,
    props: Vec<(String, Vec<(String, Json)>)>,
}

impl Frame {
    fn new(parent: &str) -> Self {
        Self { parent: parent.to_owned(), next: 0, seen: HashSet::new(), created: vec![], props: vec![] }
    }
}

thread_local! {
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// Renders the component and morphs it in. Its children render themselves: what it renders for
/// one it has is a placeholder, which the page fills with the child it already has.
fn render(instance: &Rc<Instance>) {
    let errors = instance.errors.borrow().clone();
    FRAMES.with(|f| f.borrow_mut().push(Frame::new(&instance.id)));
    let rendered = instance.component.render(&instance.id, &errors);
    let frame = FRAMES.with(|f| f.borrow_mut().pop()).expect("pushed above");

    let gone: Vec<(String, String)> =
        instance.children.borrow().iter().filter(|(key, _)| !frame.seen.contains(*key)).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (key, id) in gone {
        instance.children.borrow_mut().remove(&key);
        drop_instance(&id);
    }

    match rendered {
        Ok((html, tag)) => {
            let state = instance.component.state();
            let json = state.to_string();
            *instance.state.borrow_mut() = state;
            *instance.tag.borrow_mut() = tag;
            let sets = instance.sets.get() as f64;
            let _ = ui().call("render", &[instance.id.as_str().into(), html.into(), json.into(), sets.into()]);
        }
        Err(error) => console_error(error),
    }
    // New children are on the page now: start them as the page sees them.
    for id in frame.created {
        if let Some(child) = find(&id) {
            render(&child);
        }
    }
    for (id, props) in frame.props {
        if let Some(child) = find(&id) {
            enqueue(&child, Event::Props(props));
        }
    }
    subscribe();
}

/// A `component(...)` call while rendering in the browser.
pub(crate) fn child(child: Child) -> Result<String, String> {
    let (parent_id, key) = FRAMES.with(|f| {
        let mut frames = f.borrow_mut();
        let frame = frames.last_mut().ok_or("component() works only in a component's template")?;
        let key = child.key.clone().unwrap_or_else(|| {
            frame.next += 1;
            format!("#{}", frame.next)
        });
        if !frame.seen.insert(key.clone()) {
            return Err(format!("two children of this component have the key `{key}`"));
        }
        Ok::<_, String>((frame.parent.clone(), key))
    })?;
    let parent = find(&parent_id).ok_or("the parent has gone")?;
    let (name, mount, defaults, reactive) = kind_named(&child.name).ok_or_else(|| format!("this page's .wasm has no component called `{}`", child.name))?;

    let existing = parent.children.borrow().get(&key).cloned();
    if let Some(kept) = existing.and_then(|id| find(&id)) {
        // Kept: its own state stays. Its `#[reactive]` fields follow the parent's props.
        let state = kept.state.borrow().clone();
        let changed: Vec<(String, Json)> = reactive
            .iter()
            .filter_map(|field| child.props.get(*field).map(|value| ((*field).to_owned(), value.clone())))
            .filter(|(field, value)| state.get(field) != Some(value))
            .collect();
        if !changed.is_empty() {
            FRAMES.with(|f| f.borrow_mut().last_mut().map(|frame| frame.props.push((kept.id.clone(), changed))));
        }
        let tag = kept.tag.borrow().clone();
        return Ok(format!(r#"<{tag} u-id="{}" u-placeholder></{tag}>"#, escape(&kept.id)));
    }

    if child.lazy {
        return Ok(format!(
            r#"<div u-lazy="{}" u-props="{}" u-child="{}" u-parent="{}">{}</div>"#,
            escape(name),
            escape(&child.props.to_string()),
            escape(&key),
            escape(&parent_id),
            child.placeholder.as_deref().unwrap_or_default(),
        ));
    }

    let state = defaults(&child.props)?;
    let component = mount(state)?;
    let id = format!("w{}", NEXT_ID.with(|n| n.replace(n.get() + 1)));
    let instance = new_instance(id.clone(), name, component, Some(parent_id), Some(key));
    FRAMES.with(|f| f.borrow_mut().last_mut().map(|frame| frame.created.push(id.clone())));
    // Its own children are met in its own frame.
    FRAMES.with(|f| f.borrow_mut().push(Frame::new(&id)));
    let rendered = instance.component.render(&id, &BTreeMap::new());
    FRAMES.with(|f| f.borrow_mut().pop());
    let (html, tag) = rendered?;
    *instance.tag.borrow_mut() = tag;
    Ok(html)
}

/// A lazy child's placeholder is on screen: mount it on the server, where its `mount` hook runs,
/// then here.
fn lazy(message: &Json) {
    let (Some(id), Some(name)) = (message["root"].as_str().map(str::to_owned), message["name"].as_str().map(str::to_owned)) else { return };
    let props = serde_json::from_str::<Json>(message["props"].as_str().unwrap_or("null")).unwrap_or(Json::Null);
    let parent = message["parent"].as_str().map(str::to_owned);
    let key = message["key"].as_str().map(str::to_owned);
    // The page's query string, for `#[url]` fields.
    let query = message["query"].clone();
    spawn(async move {
        let Some((name, mount, ..)) = kind_named(&name) else {
            console_error(format!("this page's .wasm has no component called `{name}`"));
            return;
        };
        let state: Result<Json, ServerError> = call("unscripted::mount", vec![name.into(), props, query]).await;
        match state.map_err(|e| e.to_string()).and_then(mount) {
            Ok(component) => {
                let instance = new_instance(id, name, component, parent, key);
                render(&instance);
            }
            Err(error) => console_error(format!("`{name}` didn't load: {error}")),
        }
    });
}

/// Tells ui.js which topics the page's components listen to, when they change.
fn subscribe() {
    let (mut push, mut changed) = (HashSet::new(), HashSet::new());
    let instances = INSTANCES.with(|i| i.borrow().clone());
    for instance in instances {
        let state = instance.state.borrow().clone();
        for listener in instance.component.listeners() {
            match listener.kind {
                "push" => push.insert(topic(listener.topic, &state)),
                "changed" => changed.insert(topic(listener.topic, &state)),
                _ => false,
            };
        }
    }
    let (mut push, mut changed): (Vec<_>, Vec<_>) = (push.into_iter().collect(), changed.into_iter().collect());
    push.sort();
    changed.sort();
    let wanted = json!({ "push": push, "changed": changed }).to_string();
    let different = TOPICS.with(|t| t.replace(wanted.clone()) != wanted);
    if different {
        let _ = ui().call("subscribe", &[wanted.into()]);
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
    let root = CURRENT_ROOT.with(|r| r.borrow().clone());
    let message = json!({ "id": id, "call": name, "args": args, "root": root }).to_string();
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
    effects(&message["effects"]);
}

/// What the server function asked for with `dispatch`, `dispatch_to`, `redirect` or `navigate`,
/// applied once its answer is in: `{"dispatches": [{"name", "payload", "to"}], "redirect": url}`
/// or `"navigate": url`.
fn effects(effects: &Json) {
    for event in effects["dispatches"].as_array().into_iter().flatten() {
        deliver(event["name"].as_str().unwrap_or_default(), event["payload"].clone(), event["to"].as_str(), true);
    }
    if let Some(url) = effects["redirect"].as_str() {
        redirect(url);
    } else if let Some(url) = effects["navigate"].as_str() {
        navigate(url);
    }
}

// ---- A single-threaded executor ---------------------------------------------------------------

enum Slot {
    Empty,
    Waiting(LocalFuture<()>),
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
