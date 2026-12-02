# Loading states

Actions run in the browser, so most finish at once. One that waits on the server doesn't, so
show that it's waiting.

## u-loading

```html
<button u-on:click="save">Save</button>
<span u-loading="save">Saving…</span>            {# only while save runs #}
<span u-loading>Working…</span>                  {# while any of this component's actions runs #}
<span u-loading="save, publish">Busy…</span>     {# while either runs #}
<span u-loading.remove="save">All saved</span>   {# hidden while save runs #}
<span u-loading.delay="save">Saving…</span>      {# shown once save has run for 200 ms #}
```

- **The name** is an action's, including one started by an event, a poll or `$parent`. For a
  file input, it's the field: `u-loading="photo"` shows while `u-model="photo"` uploads.
- **`.remove`** hides the element instead. **`.delay`** waits 200 ms first, so quick calls don't
  flash. Together, write them in that order, `u-loading.remove.delay`: the other order isn't
  hidden by the stylesheet.
- `ui.js` hides these elements with `display: none !important`. When one shows, its own
  `display` applies.
- An element follows its own component's actions. One inside a child follows the child's.
- The `updated` hook doesn't count, even an `async` one that calls the server.

## Busy state

While any action runs, the component's root element has a `u-busy` attribute, for CSS:

```css
[u-busy] .results { opacity: .5; }
[u-busy] button { pointer-events: none; }
```

There's no `loading()` for the template, and a field won't do instead: a component renders when
an action ends, so a `saving = true` set at its start isn't seen until it's over. Use
`u-loading` or `u-busy` for what waits on the server.

A component runs one action at a time; what comes meanwhile waits its turn. `u-loading` follows
the one running.

## Forms locked while busy

While an action started by a form's `submit` runs, the form's buttons are disabled and its
fields read-only. See [Forms](forms.md#locked-while-busy).

## Work in the browser that takes a while

The WebAssembly runs on the page's thread. While an action is busy in the browser, decoding an
image or parsing a large file, the browser can't paint: `u-loading` is shown and hidden again
before anything appears, and the page doesn't respond. The same holds for an `async` action
until it waits on the server.

So split the work in two: an action that sets a flag and returns, so the component renders, and
then the work, once the browser has painted. `ui.js` can't wait for a paint, so the page's
JavaScript helps, with an [event](events.md) each way:

```rust
#[actions]
impl Report {
    pub fn build(&mut self) {
        self.working = true;
        unscripted_ui::dispatch("report:paint", ());
    }

    #[on("report:painted")]
    pub fn run(&mut self) {
        self.rows = crunch(&self.data);
        self.working = false;
    }
}
```

```html
<button u-on:click="build">Build the report</button>
{% if working %}<p>Working…</p>{% endif %}
```

```js
// A frame callback runs just before the next paint; a timeout from it runs just after.
const afterPaint = (fn) => requestAnimationFrame(() => setTimeout(fn, 0));
window.addEventListener('report:paint', () => afterPaint(() => Unscripted.dispatch('report:painted')));
```

`build` renders "Working…" as it returns, the browser paints it, and only then does `run` start.
With more than one `Report` on the page, each hears `report:painted`: put an id in the payload,
or use `Unscripted.dispatchTo`. The demo's image editor works this way: a change of setting sets
`processing`, and the work happens after the paint, once for however many changes came
meanwhile.

## Offline

```html
<p u-offline>You're offline. Saving will fail until you're back.</p>
```

`u-offline` elements show only while the page can't reach the server, and `u-online` elements
only while it can. See [Offline](offline.md).
