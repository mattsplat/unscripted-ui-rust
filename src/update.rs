//! `POST /unscripted/update`, and what actions can ask of the page: redirects, events and streamed
//! text.

use std::sync::Mutex;

use laravel::container::Inject;
use laravel::http::{IntoResponse, Json, Request, Response, Streamed};
use laravel::validation::InvalidInput;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::UnboundedSender;

use crate::render::{PropsToken, Snapshot, render_with};
use crate::{BoxFuture, Component, Components};

pub(crate) type Handler = for<'a> fn(&'a Request, Snapshot, Update) -> BoxFuture<'a, laravel::Result<Rendered>>;

/// What `ui.js` sends, JSON-encoded in the body's `update` field: the snapshot it was given, the
/// `u-model` values that changed since, the actions to run, in order, and a child's new
/// `#[reactive]` props.
#[derive(Deserialize)]
pub(crate) struct Update {
    snapshot: String,
    #[serde(default)]
    updates: Map<String, Value>,
    #[serde(default)]
    calls: Vec<Call>,
    #[serde(default)]
    props: Option<String>,
}

#[derive(Deserialize)]
struct Call {
    method: String,
    #[serde(default)]
    args: Vec<Value>,
}

/// What `/unscripted/update` answers: the component's element, rendered again with its new
/// snapshot, its validation errors, and what its actions asked the page to do.
#[derive(Serialize)]
pub(crate) struct Rendered {
    pub(crate) html: String,
    #[serde(skip_serializing_if = "InvalidInput::is_empty")]
    pub(crate) errors: InvalidInput,
    #[serde(flatten)]
    pub(crate) effects: Effects,
}

/// What actions ask the page to do, besides rendering.
#[derive(Default, Serialize)]
pub(crate) struct Effects {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) redirect: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) dispatches: Vec<Dispatch>,
}

#[derive(Serialize)]
pub(crate) struct Dispatch {
    pub(crate) name: String,
    pub(crate) payload: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) to: Option<&'static str>,
}

tokio::task_local! {
    static EFFECTS: Mutex<Effects>;
    static STREAM: UnboundedSender<String>;
}

fn with_effects(what: &str, change: impl FnOnce(&mut Effects)) {
    let done = EFFECTS.try_with(|effects| change(&mut effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner)));
    if done.is_err() {
        tracing::warn!("unscripted_ui::{what} works only inside a component's action; this call did nothing");
    }
}

/// Sends the browser to `url` once the action is done, instead of rendering the component.
///
/// ```ignore
/// pub async fn save(&mut self) -> laravel::Result<()> {
///     let post = create!(Post { ..self.form.clone() }).await?;
///     unscripted_ui::redirect(laravel::url::route(posts::show, post.id)?);
///     Ok(())
/// }
/// ```
pub fn redirect(url: impl Into<String>) {
    let url = url.into();
    with_effects("redirect", |effects| effects.redirect = Some(url));
}

/// Dispatches an event to every component on the page, this one included, once the action is
/// done. Components listen with `#[on("name")]` on an action, which gets the payload as its
/// argument. The page also gets it as a `window` `CustomEvent`, with the payload as `detail`.
pub fn dispatch(name: impl Into<String>, payload: impl Serialize) {
    push_dispatch(name.into(), payload, None);
}

/// Dispatches an event to the components of type `C` on the page only.
pub fn dispatch_to<C: Component>(name: impl Into<String>, payload: impl Serialize) {
    push_dispatch(name.into(), payload, Some(C::VIEW));
}

fn push_dispatch(name: String, payload: impl Serialize, to: Option<&'static str>) {
    let payload = serde_json::to_value(payload).unwrap_or_else(|error| {
        tracing::warn!(event = %name, %error, "an event's payload can't be serialized; sending null");
        Value::Null
    });
    with_effects("dispatch", |effects| effects.dispatches.push(Dispatch { name, payload, to }));
}

/// Adds text to the component's `u-stream="to"` element while a `#[stream]` action runs, such as
/// an AI model's reply as it arrives. The text is escaped.
///
/// ```ignore
/// #[stream]
/// pub async fn ask(&mut self) -> laravel::Result<()> {
///     while let Some(token) = reply.next().await {
///         unscripted_ui::stream("answer", &token);
///         self.answer.push_str(&token);
///     }
///     Ok(())
/// }
/// ```
pub fn stream(to: &str, text: impl std::fmt::Display) {
    send_stream(to, &text.to_string(), false);
}

/// Like [`stream`], but replaces the element's text instead of adding to it.
pub fn stream_replace(to: &str, text: impl std::fmt::Display) {
    send_stream(to, &text.to_string(), true);
}

fn send_stream(to: &str, text: &str, replace: bool) {
    let line = serde_json::json!({ "stream": { "to": to, "content": text, "replace": replace } });
    let sent = STREAM.try_with(|sender| {
        // The page may have gone; the action carries on regardless.
        let _ = sender.send(format!("{line}\n"));
    });
    if sent.is_err() {
        tracing::warn!("unscripted_ui::stream works only inside a #[stream] action; this call did nothing");
    }
}

/// Reads a request body that `ui.js` sent as `{"update": "<json>"}`: one JSON-encoded string,
/// because Laravel's input middleware trims strings and turns `""` into `null`, which is right
/// for forms but wrong for what someone is typing. Inside the string, values arrive as sent.
pub(crate) fn body<T: DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let body: Value = request.json()?;
    body.get("update")
        .and_then(Value::as_str)
        .and_then(|update| serde_json::from_str(update).ok())
        .ok_or_else(|| laravel::abort_with(400, "That isn't a component update."))
}

/// `POST /unscripted/update`: applies the browser's changes to a component, runs its actions,
/// and renders it again. When an action is `#[stream]`, the answer is newline-delimited JSON:
/// the streamed text as it comes, then the rendered component.
pub(crate) async fn update(components: Inject<Components>, request: Request) -> laravel::Result<Response> {
    let update: Update = body(&request)?;
    let snapshot: Snapshot = laravel::crypt::decrypt(&update.snapshot)
        .map_err(|_| laravel::abort_with(403, "The component's snapshot isn't valid."))?;
    let entry = *components
        .0
        .get(snapshot.c.as_str())
        .ok_or_else(|| laravel::abort_with(404, format!("`{}` isn't a registered component.", snapshot.c)))?;

    if !update.calls.iter().any(|call| entry.streaming.contains(&call.method.as_str())) {
        return Ok(Json((entry.update)(&request, snapshot, update).await?).into_response());
    }

    // Laravel saves the session before a streamed body goes out, so a streaming action's
    // session changes don't last. That's said in the docs for `#[stream]`.
    Ok(Streamed::channel(move |sender| async move {
        let (lines, mut receiver) = tokio::sync::mpsc::unbounded_channel::<String>();
        let work = async {
            // The scope owns the sender, so the channel closes when the actions are done.
            STREAM.scope(lines, (entry.update)(&request, snapshot, update)).await
        };
        let forward = async {
            while let Some(line) = receiver.recv().await {
                sender.send(line).await?;
            }
            Ok::<_, laravel::Error>(())
        };
        let (rendered, forwarded) = tokio::join!(work, forward);
        forwarded?;
        let last = match rendered {
            Ok(rendered) => serde_json::to_value(rendered).unwrap_or(Value::Null),
            Err(error) => {
                let status = error.status().as_u16();
                tracing::error!(%error, "A streaming component action failed");
                let message = if status >= 500 { "Server Error".to_owned() } else { error.to_string() };
                serde_json::json!({ "error": { "status": status, "message": message } })
            }
        };
        sender.send(format!("{last}\n")).await
    })
    .content_type("application/x-ndjson")
    .into_response())
}

pub(crate) async fn handle<C: Component>(request: &Request, snapshot: Snapshot, update: Update) -> laravel::Result<Rendered> {
    let Snapshot { s: mut state, id, k: children, .. } = snapshot;

    // A kept child's new `#[reactive]` props, which its parent rendered.
    if let Some(props) = update.props {
        let props: PropsToken = laravel::crypt::decrypt(&props)
            .map_err(|_| laravel::abort_with(403, "The component's props aren't valid."))?;
        if props.c != C::VIEW {
            return Err(laravel::abort_with(403, "Those props are for another component."));
        }
        for (field, value) in props.p {
            if C::REACTIVE.contains(&field.as_str()) {
                state[field] = value;
            }
        }
    }

    let mut changed: Vec<String> = Vec::new();
    for (path, value) in update.updates {
        let field = path.split('.').next().unwrap_or_default().to_owned();
        if !C::WRITABLE.contains(&field.as_str()) {
            return Err(laravel::abort_with(403, format!("`{field}` can't be set from the browser.")));
        }
        set_path(&mut state, &path, value);
        if !changed.contains(&field) {
            changed.push(field);
        }
    }

    let mut component: C = serde_json::from_value(state)
        .map_err(|error| laravel::abort_with(422, format!("{} can't take that input: {error}", C::VIEW)))?;

    let (errors, effects) = EFFECTS
        .scope(Mutex::new(Effects::default()), async {
            let mut errors = InvalidInput::new();
            for field in &changed {
                if let Err(error) = component.__updated(request, field).await {
                    match error.downcast_ref::<InvalidInput>() {
                        Some(invalid) => {
                            let effects = EFFECTS.with(|effects| std::mem::take(&mut *effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner)));
                            return Ok((invalid.clone(), effects));
                        }
                        None => return Err(error),
                    }
                }
            }
            for call in update.calls {
                if call.method == "$refresh" {
                    continue;
                }
                if let Err(error) = component.__call(request, &call.method, call.args).await {
                    match error.downcast_ref::<InvalidInput>() {
                        Some(invalid) => {
                            errors = invalid.clone();
                            break;
                        }
                        None => return Err(error),
                    }
                }
            }
            let effects = EFFECTS.with(|effects| std::mem::take(&mut *effects.lock().unwrap_or_else(std::sync::PoisonError::into_inner)));
            Ok((errors, effects))
        })
        .await?;

    let element = render_with(&component, &errors, id, children, "")?;
    Ok(Rendered { html: element.html, errors, effects })
}

/// Sets a dotted path, such as `form.title` or `items.0.name`, in a JSON value.
pub(crate) fn set_path(target: &mut Value, path: &str, value: Value) {
    let mut current = target;
    let mut segments = path.split('.').peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        current = match current {
            Value::Array(items) => match segment.parse::<usize>() {
                Ok(index) if index < items.len() => &mut items[index],
                _ => return,
            },
            Value::Object(map) => map.entry(segment.to_owned()).or_insert(Value::Null),
            _ => return,
        };
        if last {
            *current = value;
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::with_root_attributes;

    #[test]
    fn root_attributes_go_in_the_first_element() {
        assert_eq!(
            with_root_attributes("\n<!-- hi -->\n<div class=\"a\">x</div>", " u-x").unwrap(),
            ("\n<!-- hi -->\n<div u-x class=\"a\">x</div>".to_owned(), "div".to_owned())
        );
        assert_eq!(with_root_attributes("<p>x</p>", " u-x").unwrap(), ("<p u-x>x</p>".to_owned(), "p".to_owned()));
        assert!(with_root_attributes("just text", " u-x").is_none());
    }

    #[test]
    fn dotted_paths_set_nested_values() {
        let mut state = serde_json::json!({ "form": { "title": "" }, "items": [{ "n": 1 }] });
        set_path(&mut state, "form.title", "Hi".into());
        set_path(&mut state, "items.0.n", 2.into());
        set_path(&mut state, "items.5.n", 2.into());
        assert_eq!(state, serde_json::json!({ "form": { "title": "Hi" }, "items": [{ "n": 2 }] }));
    }
}
