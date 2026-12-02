# Events

Components talk to each other with events. One component dispatches a name and a payload, and
every component on the page that listens for that name runs an action with it. Each event is
also fired on `window`, so the page's own JavaScript hears it, and the page can send events in.

## Dispatching

```rust
#[actions]
impl Editor {
    pub async fn save(&mut self) -> Result<(), ServerError> {
        let id = save_note(self.draft.clone()).await?;
        unscripted_ui::dispatch("note-saved", id);
        Ok(())
    }
}
```

The payload is anything serde can serialize: a number, a struct, `()` for none.
`unscripted_ui::dispatch_to::<Sidebar>("note-saved", id)` reaches only components of that type,
every one on the page.

From a template, with no action of your own:

```html
<button u-on:click="$dispatch('note-saved', 3)">Tell everyone</button>
<button u-on:click="$dispatchTo('sidebar', 'note-saved', {id: 3})">Tell the sidebar</button>
```

`$dispatchTo` takes the component's name, as in `component("sidebar")`.

- Listeners hear an event straight away, before the action that dispatched it has finished or
  rendered.
- `dispatch` and `dispatch_to` work in **actions**, which run in the browser, and in
  **`#[server]` functions**: there, the events go back with the function's answer, and the
  page's listeners hear them once it arrives, after the waiting action has carried on. In
  [tests](testing.md), both are recorded (`assert_dispatched("note-saved")`).

## Listening

```rust
#[actions]
impl Sidebar {
    #[on("note-saved")]
    pub async fn refresh(&mut self, id: u64) -> Result<(), ServerError> {
        self.notes = list_notes().await?;
        self.highlight = Some(id);
        Ok(())
    }
}
```

Every component on the page with an `#[on("note-saved")]` action runs it, the dispatching
component included, and renders again.

- A listener is an ordinary action: a `pub fn` or `pub async fn` taking `&mut self`. The page
  can call it too.
- The payload is its one argument, read from JSON as the argument's type. An event sent with
  `()` has no payload, so its listener takes no argument, or an `Option`. A payload that doesn't
  fit the type fails the action, with a message in the console.
- One action can listen for several events: repeat the attribute.
- A component that's busy with another action runs the listener after it.
- `#[on("online")]` and `#[on("offline")]` hear the page lose and find the server: see
  [Offline](offline.md). They aren't fired on `window`, where the browser has its own `online`
  and `offline` events. `#[on(changed = "topic")]` and `#[on(push = "topic")]` hear the
  server: see [Live updates](live-updates.md).

## To the page's JavaScript

Every event a component dispatches, with `dispatch`, `dispatch_to`, `$dispatch` or
`$dispatchTo`, is also fired on `window` as a `CustomEvent`, with the payload as its `detail`:

```js
window.addEventListener('note-saved', (e) => console.log(e.detail)); // 3
```

An event sent with `()` has a `detail` of `null`.

## From the page's JavaScript

```js
Unscripted.dispatch('note-saved', 3);
Unscripted.dispatchTo('sidebar', 'note-saved', 3);
```

- These reach the components listening with `#[on("note-saved")]`, as a component's event does.
- A plain `window.dispatchEvent(new CustomEvent('note-saved'))` doesn't reach components: use
  `Unscripted.dispatch`.
- What the page sends isn't fired back on `window`, so a page can forward its own events safely:
  `addEventListener('x', (e) => Unscripted.dispatch('x', e.detail))`.
- `window.Unscripted` is there once `ui.js` has loaded, so put your script after
  `unscripted_scripts()`. Events sent before the WebAssembly has started wait, and are delivered
  once it has.
- There's no call for running an action directly. Listen for an event with `#[on]`, and send it
  with `Unscripted.dispatchTo`.

## Working with other code

This is how a component works with code that isn't a component: a chart library, a map, a game
written in Rust and drawn with WebGL. The other code tells the page what happens, the page
passes it on, and the component asks for things back with its own events, which the page hands
to the other code:

```js
// The game says what happens; the HUD hears it.
for (const name of ['game-score', 'game-over']) {
    window.addEventListener(name, (e) => Unscripted.dispatch(name, e.detail));
}
// The HUD asks the game for things.
window.addEventListener('game:start', (e) => window.game.start(e.detail));
```

```rust
#[actions]
impl Hud {
    pub fn start(&mut self) {
        unscripted_ui::dispatch("game:start", self.level);
    }

    #[on("game-score")]
    pub fn scored(&mut self, score: u32) {
        self.score = score;
    }
}
```

Use different names for each direction, so a component's request isn't mistaken for news.
The listeners run in the browser at the other code's pace, with no server call. Mark the
element the other code draws in with `u-ignore`, so renders leave it alone. The demo's Outpost
HUD and data lab work this way.

## Between parents and children

A child tells its parent with `dispatch_to`, or calls it with `$parent.action()`. See
[Nested components](nested-components.md#talking-to-the-parent).

## Redirecting

An action can also send the browser somewhere: `unscripted_ui::redirect(url)` with a full page
load, or `unscripted_ui::navigate(url)` without one. Both happen at once, while the action runs.
From a `#[server]` function, they happen when its answer reaches the page.
See [Navigation](navigation.md).
