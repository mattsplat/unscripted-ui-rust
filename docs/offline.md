# Offline

Your components run in the browser, so most of what they do needs no server: with the network
gone, buttons still work, inputs still bind, and templates still render. Only `#[server]` calls,
and what's built on them, need the server. This page covers what keeps working, how a component
finds out the server is gone, and how to keep the user's work until it's back.

## What keeps working

Everything that runs in the wasm:

- **Actions** that don't call the server, with their arguments, `u-on` modifiers and
  `u-confirm`.
- **`u-model`**, and the **`updated` hook** it runs.
- **Rendering**, children and [nested components](nested-components.md), `#[reactive]` props,
  `u-transition`, `u-key`.
- **Events** between components on the page: `dispatch`, `dispatch_to`, `#[on("name")]`, and the
  page's own JavaScript with `Unscripted.dispatch`.
- **Anything you compute in Rust.** Filtering and sorting a list, validating a form, rendering
  Markdown, parsing a CSV, editing an image: if the code is in your components crate and needs
  no server, it works offline exactly as it does online. The demo's Markdown editor renders its
  preview with the same function the server uses, offline too.
- `u-poll` and `u-init` keep calling their actions; whether those work depends on whether they
  call the server.

What needs the server:

- **`#[server]` calls** fail at once (see below).
- **[Lazy components](server-rendering.md#lazy-components)** stay as their placeholder: the
  server mounts them.
- **[Uploads](file-uploads.md)** fail, and say so in the error panel.
- **[`u-navigate`](navigation.md)** falls back to a full page load, which the browser can't do
  offline.
- **[Live updates](live-updates.md):** polling stops finding changes, and `publish`ed data is
  missed.

## Knowing when it's offline

```rust
#[actions]
impl Chat {
    #[on("offline")]
    pub fn offline(&mut self) {
        self.notice = Some("Offline. You can keep typing.".into());
    }

    #[on("online")]
    pub fn online(&mut self) {
        self.notice = Some("Back online.".into());
    }
}
```

```html
<span u-offline>Offline: your changes are kept here.</span>
<button u-online u-on:click="save">Save</button>
```

`#[on("offline")]` and `#[on("online")]` actions run on every component on the page when it
loses and finds the server. `u-offline` elements show only while it's lost, and `u-online`
elements hide. The `<html>` element has a `u-is-offline` attribute meanwhile, for your CSS.

What counts as losing the server depends on the [transport](websockets.md#socket-or-http):

- **HTTP (`Ui::new()`):** a call or a poll that can't reach the server, or the browser's own
  `offline` event. It's back when a call or poll gets through, or the browser says it's online.
- **Socket (`Ui::new().socket()`):** the socket closing, or the browser's `offline` event. It's
  back when the socket reconnects.

With HTTP, a page that isn't calling or polling only learns the server has gone from the
browser, which knows about the network, not your server. The next call finds out.

`#[on("online")]` doesn't run when the page first loads online; `#[on("offline")]` does run if
the page can't reach the server from the start.

## Server calls that fail

A `#[server]` call made with no network fails with a `ServerError` whose `is_offline()` is true
(its `status` is 0). Handle it where the user's work is at stake:

```rust
pub async fn save(&mut self) {
    match save_count(self.count).await {
        Ok(saved) => {
            self.saved = saved;
            self.problem = None;
        }
        Err(error) if error.is_offline() => {
            self.problem = Some("You're offline: keep counting, and save when you're back.".into());
        }
        Err(error) => self.problem = Some(error.message),
    }
}
```

If the action passes the error on with `?` instead, it's written to the browser console and
nothing else happens: offline errors don't open the error panel.

- **A call can fail after the server did the work.** If the socket drops while a call is
  waiting, the call fails as offline, though the server may have finished it.
- **Behind a proxy,** an app server that's down can answer with the proxy's `502` or `503`
  rather than no answer at all. That's a `ServerError` with that status, not an offline one.

## Keeping work to send later

Keep what the user did in the component's state, and send it when the page is back. The demo's
collaborative editor works this way: each edit is added to `pending`, and `flush` sends what's
waiting. Offline, the call fails and the edits stay; `#[on("online")]` sends them all as one.

A smaller version, for notes saved on the server:

```rust
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/notes.html")]
pub struct Notes {
    pub draft: String,
    notes: Vec<String>,
    /// Written here, not yet saved on the server.
    pending: Vec<String>,
    problem: Option<String>,
}

#[actions]
impl Notes {
    pub async fn add(&mut self) {
        let note = std::mem::take(&mut self.draft);
        self.notes.push(note.clone());
        self.pending.push(note);
        self.flush().await;
    }

    #[on("online")]
    pub async fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        match save_notes(self.pending.clone()).await {
            Ok(()) => {
                self.pending.clear();
                self.problem = None;
            }
            // Keep them: `online` sends them again.
            Err(error) if error.is_offline() => {}
            Err(error) => self.problem = Some(error.message),
        }
    }
}

#[server]
pub async fn save_notes(notes: Vec<String>) -> Result<(), ServerError> {
    // Check and store them...
    Ok(())
}
```

```html
<div>
    <ul>{% for note in notes %}<li>{{ note }}</li>{% endfor %}</ul>
    {% if pending %}<p>{{ pending|length }} waiting to be saved.</p>{% endif %}
    {% if problem %}<p class="error">{{ problem }}</p>{% endif %}
    <form u-on:submit.prevent="add"><input u-model="draft"> <button>Add</button></form>
</div>
```

Things to plan for:

- **Sending twice.** Make what you send safe to repeat, such as with an id made in the browser,
  or as the editor does, with a format that merges (it uses a CRDT, `yrs`).
- **Edits from both sides.** While a page is offline, others may change the same data. Decide
  what wins, or merge, when the queued work arrives.
- **There's no timer to retry on.** Retry from `#[on("online")]`, from the next action, or from a
  `u-poll` element.

## What doesn't survive a reload

A component's state lives in the wasm's memory, and so does anything in a `thread_local!`. A
reload starts the page again from what the server renders, so:

- **Pending work is lost** unless the server had it. The demo's encrypted chat makes a new key
  pair on each load for the same reason.
- **The page can't load at all offline:** there's no service worker, so reloading with no
  network gives the browser's offline page.

To keep a draft across reloads, the page's JavaScript can hold it in `localStorage` for the
component. The component sends it out as an event, and the page sends it back when the wasm has
started:

```rust
// In Notes' #[actions] block:
    fn updated(&mut self, field: &str) {
        if field == "draft" {
            unscripted_ui::dispatch("notes-draft", &self.draft); // a `notes-draft` event on window
        }
    }

    #[on("notes-restore")]
    pub fn restore(&mut self, draft: String) {
        self.draft = draft;
    }
```

```html
<!-- after {{ unscripted_scripts(...) }} -->
<script>
    addEventListener('notes-draft', (e) => localStorage.setItem('notes-draft', e.detail));
    if (localStorage.getItem('notes-draft')) Unscripted.dispatch('notes-restore', localStorage.getItem('notes-draft'));
</script>
```

`Unscripted.dispatch` waits for the wasm if it hasn't started yet. Send an empty draft the same
way from `add`, so a saved note isn't restored.
