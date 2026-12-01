//! Rendering a component, the children its template mounts, and mounting components lazily.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use laravel::container::Inject;
use laravel::http::{Json, Request};
use laravel::validation::InvalidInput;
use laravel::view::minijinja::value::Kwargs;
use laravel::view::minijinja::{self, Environment, ErrorKind};
use laravel::view::view;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::update::{body, set_path};
use crate::{BoxFuture, Component, Components};

/// A component's rendered element, with what its parent needs to keep it on the next render.
pub(crate) struct Element {
    pub(crate) html: String,
    pub(crate) tag: String,
    pub(crate) id: String,
}

/// Mounts a child from its props, for a template: `fn(props, extra root attributes)`.
pub(crate) type Mount = fn(Value, &str) -> laravel::Result<Element>;

/// Mounts a component lazily, after the page has loaded: `fn(request, props, id)`.
pub(crate) type LazyMount = for<'a> fn(&'a Request, Value, String) -> BoxFuture<'a, laravel::Result<Element>>;

pub(crate) fn new_id() -> String {
    laravel::str::random(16)
}

/// The component's name, state, id and children, encrypted so the browser can't change them. The
/// browser changes state only through `updates`, which are checked against
/// [`Component::WRITABLE`].
#[derive(Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) c: String,
    pub(crate) s: Value,
    pub(crate) id: String,
    /// The component's children, by key.
    #[serde(default)]
    pub(crate) k: HashMap<String, Child>,
}

/// A child component, as its parent's snapshot remembers it: the tag of its root element and its
/// id, so the parent's next render can leave a placeholder that the browser fills with the child
/// it already has.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Child {
    tag: String,
    id: String,
}

/// What a lazy placeholder asks `/unscripted/mount` for, encrypted: which component, its props,
/// and the id its parent knows it by.
#[derive(Serialize, Deserialize)]
pub(crate) struct LazyToken {
    pub(crate) c: String,
    pub(crate) p: Value,
    pub(crate) id: String,
}

/// A kept child's new `#[reactive]` props, encrypted, for the browser to pass on to it.
#[derive(Serialize, Deserialize)]
pub(crate) struct PropsToken {
    pub(crate) c: String,
    pub(crate) p: serde_json::Map<String, Value>,
}

pub(crate) fn render_with<C: Component>(
    component: &C,
    errors: &InvalidInput,
    id: String,
    children: HashMap<String, Child>,
    extra: &str,
) -> laravel::Result<Element> {
    let state = serde_json::to_value(component)
        .map_err(|error| laravel::abort_with(500, format!("{} can't be serialized: {error}", C::VIEW)))?;

    // The template's `component(...)` calls record the children in this frame.
    let (html, children) = {
        let _frame = Frame::push(children);
        let html = view(C::VIEW, &state).with_errors(errors).render()?.into_string();
        (html, Frame::children())
    };

    let snapshot = laravel::crypt::encrypt(Snapshot { c: C::VIEW.to_owned(), s: state.clone(), id: id.clone(), k: children })?;
    let mut attributes = format!(
        r#" u-component="{}" u-id="{}" u-snapshot="{}" u-data="{}""#,
        escape(C::VIEW),
        escape(&id),
        escape(&snapshot),
        escape(&state.to_string()),
    );
    if !C::LISTENERS.is_empty() {
        attributes.push_str(&format!(r#" u-listen="{}""#, escape(&listeners::<C>(&state)?.to_string())));
    }
    if !C::URL.is_empty() {
        attributes.push_str(&format!(r#" u-url="{}""#, escape(&serde_json::json!(C::URL).to_string())));
    }
    attributes.push_str(extra);

    let (html, tag) = with_root_attributes(&html, &attributes).ok_or_else(|| {
        laravel::abort_with(500, format!("The `{}` template needs one root element.", C::VIEW))
    })?;
    Ok(Element { html, tag, id })
}

/// The component's listeners for the browser, with each channel's `{field}`s filled from its state.
fn listeners<C: Component>(state: &Value) -> laravel::Result<Value> {
    let mut listeners = Vec::new();
    for listener in C::LISTENERS {
        let mut channel = String::new();
        let mut rest = listener.channel;
        while let Some(open) = rest.find('{') {
            let close = rest[open..].find('}').map(|close| open + close).ok_or_else(|| {
                laravel::abort_with(500, format!("`{}` has a `{{` without a `}}`.", listener.channel))
            })?;
            let path = &rest[open + 1..close];
            let value = path.split('.').try_fold(state, |value, key| match value {
                Value::Array(items) => key.parse::<usize>().ok().and_then(|index| items.get(index)),
                value => value.get(key),
            });
            let value = match value {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Number(number)) => number.to_string(),
                Some(Value::Bool(flag)) => flag.to_string(),
                _ => {
                    return Err(laravel::abort_with(
                        500,
                        format!("{} has no `{path}` for the channel `{}`.", C::VIEW, listener.channel),
                    ));
                }
            };
            channel.push_str(&rest[..open]);
            channel.push_str(&value);
            rest = &rest[close + 1..];
        }
        channel.push_str(rest);
        listeners.push(serde_json::json!({
            "kind": listener.kind,
            "channel": channel,
            "event": listener.event,
            "method": listener.method,
        }));
    }
    Ok(Value::Array(listeners))
}

/// Puts `attributes` in the template's first element tag, and returns that tag's name too.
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

// ---- Children ----------------------------------------------------------------------------------

/// The children of the component being rendered: the ones it had (`previous`) and the ones this
/// render has mounted or kept so far. Rendering is synchronous, so a thread-local stack holds
/// one frame per component being rendered, the innermost on top.
struct Frame {
    previous: HashMap<String, Child>,
    current: HashMap<String, Child>,
    next_index: usize,
}

thread_local! {
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// Pops its frame when dropped, so a failed render doesn't leave it behind.
struct FrameGuard;

impl Drop for FrameGuard {
    fn drop(&mut self) {
        FRAMES.with(|frames| frames.borrow_mut().pop());
    }
}

impl Frame {
    fn push(previous: HashMap<String, Child>) -> FrameGuard {
        FRAMES.with(|frames| frames.borrow_mut().push(Frame { previous, current: HashMap::new(), next_index: 0 }));
        FrameGuard
    }

    fn children() -> HashMap<String, Child> {
        FRAMES.with(|frames| frames.borrow_mut().last_mut().map(|frame| std::mem::take(&mut frame.current)).unwrap_or_default())
    }
}

pub(crate) fn register_function(environment: &mut Environment<'static>, components: Components) {
    environment.add_function(
        "component",
        move |name: String, props: Option<minijinja::Value>, kwargs: Kwargs| component_function(&components, &name, props, &kwargs),
    );
}

/// The `component(name, props, key=..., lazy=..., placeholder=...)` template function: mounts a
/// registered component, or, inside a component that already has this child, leaves a
/// placeholder for the one the page has, which keeps its own state.
fn component_function(
    components: &Components,
    name: &str,
    props: Option<minijinja::Value>,
    kwargs: &Kwargs,
) -> Result<minijinja::Value, minijinja::Error> {
    let fail = |message: String| minijinja::Error::new(ErrorKind::InvalidOperation, message);
    let key: Option<minijinja::Value> = kwargs.get("key")?;
    let lazy: Option<bool> = kwargs.get("lazy")?;
    let placeholder: Option<String> = kwargs.get("placeholder")?;
    kwargs.assert_all_used()?;
    let entry = components.0.get(name).ok_or_else(|| fail(format!("`{name}` isn't a registered component")))?;
    let props = serde_json::to_value(&props).map_err(|error| fail(error.to_string()))?;
    let reactive = reactive_props(&props, entry.reactive);

    let found = FRAMES.with(|frames| {
        let mut frames = frames.borrow_mut();
        let frame = frames.last_mut()?;
        let key = match &key {
            Some(key) => key.to_string(),
            None => {
                frame.next_index += 1;
                format!("#{}", frame.next_index)
            }
        };
        if frame.current.contains_key(&key) {
            return Some(Err(fail(format!("two children of this component have the key `{key}`"))));
        }
        let kept = frame.previous.get(&key).cloned();
        Some(Ok((key, kept)))
    });
    let (key, kept) = match found {
        Some(found) => {
            let (key, kept) = found?;
            (Some(key), kept)
        }
        None => (None, None),
    };
    let hash = reactive.as_ref().map(|(hash, _)| format!(r#" u-props-hash="{hash}""#)).unwrap_or_default();

    let (html, child) = if let Some(child) = kept {
        // The page has this child: it keeps its state, and takes new `#[reactive]` props, if any.
        let mut attributes = hash;
        if let Some((_, props)) = reactive {
            let token = laravel::crypt::encrypt(PropsToken { c: name.to_owned(), p: props }).map_err(|error| fail(error.to_string()))?;
            attributes.push_str(&format!(r#" u-props="{}""#, escape(&token)));
        }
        (format!(r#"<{0} u-id="{1}" u-placeholder{2}></{0}>"#, child.tag, escape(&child.id), attributes), child)
    } else if lazy.unwrap_or(false) {
        let id = new_id();
        let token = laravel::crypt::encrypt(LazyToken { c: name.to_owned(), p: props, id: id.clone() })
            .map_err(|error| fail(error.to_string()))?;
        let html = format!(
            r#"<div u-id="{}" u-lazy="{}"{hash}>{}</div>"#,
            escape(&id),
            escape(&token),
            escape(placeholder.as_deref().unwrap_or_default())
        );
        (html, Child { tag: "div".into(), id })
    } else {
        if entry.has_mount {
            return Err(fail(format!(
                "`{name}` has a `mount` hook, which a template can't wait for: mount it with lazy=true, or with unscripted_ui::mount in a handler"
            )));
        }
        let element = (entry.mount)(props, &hash).map_err(|error| fail(format!("{name}: {error}")))?;
        (element.html, Child { tag: element.tag, id: element.id })
    };

    if let Some(key) = key {
        FRAMES.with(|frames| {
            if let Some(frame) = frames.borrow_mut().last_mut() {
                frame.current.insert(key, child);
            }
        });
    }
    Ok(minijinja::Value::from_safe_string(html))
}

/// The `#[reactive]` props, and a hash of them that tells the browser whether they changed.
fn reactive_props(props: &Value, reactive: &[&str]) -> Option<(String, serde_json::Map<String, Value>)> {
    if reactive.is_empty() {
        return None;
    }
    let picked: serde_json::Map<String, Value> = reactive
        .iter()
        .filter_map(|field| props.get(*field).map(|value| ((*field).to_owned(), value.clone())))
        .collect();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    Value::Object(picked.clone()).to_string().hash(&mut hasher);
    Some((format!("{:x}", hasher.finish()), picked))
}

// ---- Mounting ----------------------------------------------------------------------------------

/// The component's `Default`, with the props over it.
fn from_props<C: Component + Default>(props: Value) -> laravel::Result<Value> {
    let mut state = serde_json::to_value(C::default())
        .map_err(|error| laravel::abort_with(500, format!("{} can't be serialized: {error}", C::VIEW)))?;
    match props {
        Value::Null => {}
        Value::Object(props) => {
            for (key, value) in props {
                set_path(&mut state, &key, value);
            }
        }
        _ => return Err(laravel::abort_with(500, format!("{}'s props must be a map", C::VIEW))),
    }
    Ok(state)
}

fn decode<C: Component>(state: Value) -> laravel::Result<C> {
    serde_json::from_value(state)
        .map_err(|error| laravel::abort_with(500, format!("{} can't take those props: {error}", C::VIEW)))
}

/// Mounts a child from a template: its `Default`, with the props over it. No `mount` hook: the
/// template can't wait for one.
pub(crate) fn mount_child<C: Component + Default>(props: Value, extra: &str) -> laravel::Result<Element> {
    let component: C = decode(from_props::<C>(props)?)?;
    render_with(&component, &InvalidInput::new(), new_id(), HashMap::new(), extra)
}

/// A component mounted for a request: its `Default`, the props, its `#[url]` fields from the
/// query string, then its `mount` hook.
pub(crate) async fn mounted<C: Component + Default>(request: &Request, props: Value, url: bool) -> laravel::Result<C> {
    let mut state = from_props::<C>(props)?;
    if url {
        from_query::<C>(request, &mut state);
    }
    let mut component: C = decode(state)?;
    component.__mount(request).await?;
    Ok(component)
}

pub(crate) async fn mount_lazy<C: Component + Default>(request: &Request, props: Value, id: String) -> laravel::Result<Element> {
    let component = mounted::<C>(request, props, true).await?;
    render_with(&component, &InvalidInput::new(), id, HashMap::new(), "")
}

/// Sets the `#[url]` fields the query string has, as the type their default has: a number, a
/// bool, or text.
fn from_query<C: Component>(request: &Request, state: &mut Value) {
    let Some(query) = request.uri().query() else { return };
    for (key, value) in form_urlencoded::parse(query.as_bytes()) {
        if !C::URL.contains(&key.as_ref()) {
            continue;
        }
        let current = state.get(key.as_ref()).cloned().unwrap_or(Value::Null);
        let value = match current {
            Value::Number(_) => value
                .parse::<i64>()
                .map(Value::from)
                .ok()
                .or_else(|| value.parse::<f64>().ok().map(Value::from)),
            Value::Bool(_) => Some(Value::Bool(value == "1" || value == "true")),
            Value::String(_) | Value::Null => Some(Value::String(value.clone().into_owned())),
            _ => serde_json::from_str(&value).ok(),
        };
        // A value that doesn't fit, such as `?page=abc`, keeps the default.
        if let Some(value) = value {
            state[key.as_ref()] = value;
        }
    }
}

/// `POST /unscripted/mount`: mounts a lazy component, once its placeholder is on the page.
pub(crate) async fn lazy(components: Inject<Components>, request: Request) -> laravel::Result<Json<Value>> {
    #[derive(Deserialize)]
    struct Body {
        token: String,
    }
    let Body { token } = body(&request)?;
    let token: LazyToken = laravel::crypt::decrypt(&token)
        .map_err(|_| laravel::abort_with(403, "The component's token isn't valid."))?;
    let entry = components
        .0
        .get(token.c.as_str())
        .ok_or_else(|| laravel::abort_with(404, format!("`{}` isn't a registered component.", token.c)))?;
    let element = (entry.lazy)(&request, token.p, token.id).await?;
    Ok(Json(serde_json::json!({ "html": element.html })))
}
