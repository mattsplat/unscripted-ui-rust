# Polling

A component can run an action on a timer, or once when an element appears. For data that
changes on the server, [live updates](live-updates.md) are usually better: they cost nothing
while nothing changes.

## On a timer

```html
<div u-poll.5s="refresh">
    {{ visitors }} people here
</div>
```

```rust
#[actions]
impl Visitors {
    pub async fn refresh(&mut self) -> Result<(), ServerError> {
        self.visitors = visitor_count().await?;
        Ok(())
    }
}

#[server]
pub async fn visitor_count() -> Result<u64, ServerError> {
    // ...count them
    Ok(12)
}
```

`u-poll` calls the action every 5 seconds while the element is on the page. Other intervals:
`.500ms`, `.30s`. With no interval, it's every 2 seconds.

- **Hidden tabs are skipped.** While the tab isn't shown, the timer's calls are left out, and
  there's no call to catch up when it's shown again: the next one comes on time.
- The timer stops when the element leaves the page, and starts again if a render changes the
  attribute.
- Each call is an ordinary action. It waits its turn behind one that's running, and it counts
  for `u-loading`: an unnamed `u-loading` shows during every poll, so name the action you mean.
- The action needn't call the server. The demo's Outpost HUD has `u-poll.1s="tick"` to drop old
  lines from its kill feed, in the browser. With no action, `u-poll` just renders again.
- Every page polling the server is a request per page per interval. For many pages watching the
  same data, prefer `changed`, below.

## When the server says something changed

```rust
#[actions]
impl Visitors {
    #[on(changed = "visitors")]
    pub async fn refresh(&mut self) -> Result<(), ServerError> {
        self.visitors = visitor_count().await?;
        Ok(())
    }
}
```

`unscripted_ui::changed("visitors")` on the server runs that action on every page listening.
With `Ui::new()`, pages find out by asking the server, every 5 seconds unless you set it:

```rust
providers.add(unscripted_ui::Ui::new().poll(2000)); // ask every 2 seconds
```

That's one `POST` per page per interval, for all its topics together, and only while one of its
components listens with `#[on(changed = ...)]` and the tab is shown. With `Ui::new().socket()`
there's nothing to ask: changes are pushed at once, and `.poll` doesn't apply. See
[Live updates](live-updates.md) and [WebSockets](websockets.md).

## Once, when it appears

```html
<div u-init="load_stats">...</div>
```

`u-init` calls the action once, just after the element first appears in the browser. For data a
component needs from the start, its [`mount` hook](lifecycle-hooks.md#mount) is usually simpler:
it runs on the server, before the first render, so the data is in the first page.

## When a component appears on screen

```html
{{ component("weather", {"city": city}, lazy=true, placeholder="Loading weather…") }}
```

A lazy child renders as its placeholder, and is mounted on the server, with its `mount` hook,
once the placeholder is on screen. See [Nested components](nested-components.md#lazy-children).
