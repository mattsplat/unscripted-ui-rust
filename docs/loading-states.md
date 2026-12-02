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
  file input, it's the field: `u-loading="photo"` shows while `u-model="photo"` uploads. For the
  `updated` hook, it's the field too: `u-loading="query"` shows while `updated("query")` runs.
- **`.remove`** hides the element instead. **`.delay`** waits 200 ms first, so quick calls don't
  flash. They combine in either order: `u-loading.remove.delay` or `u-loading.delay.remove`.
- `ui.js` hides these elements with `display: none !important`. When one shows, its own
  `display` applies.
- An element follows its own component's actions. One inside a child follows the child's.

## Busy state

While any action or `updated` hook runs, the component's root element has a `u-busy` attribute,
for CSS:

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

While an action started by a form's `submit` runs, the form's text fields are read-only and its
buttons, checkboxes, radios and selects disabled. See [Forms](forms.md#locked-while-busy).

## Work in the browser that takes a while

The WebAssembly runs on the page's thread. While an action is busy in the browser, decoding an
image or parsing a large file, the browser can't paint, and the page doesn't respond.

So when the component has a `u-loading` that **names** the action (or, for the `updated` hook,
the field), `ui.js` shows it, and the component's `u-busy`, first, and starts the action once
the browser has painted them:

```html
<button u-on:click="build">Build the report</button>
<span u-loading="build">Working…</span>
```

"Working…" shows, the work runs, and it goes when the work ends. That costs the action one frame
(about 16 ms) before it starts, so only these actions wait for it: one with no `u-loading` naming
it starts at once.

- A plain `u-loading` (no name) and `.delay` don't wait for a paint, so they show only for
  waits on the server: with every action, or for 200 ms, they'd mostly flash.
- `[u-busy]` styles alone don't either: add a `u-loading` naming the action.
- An action that comes while the component is busy with another waits its turn, and starts as
  that one ends, without a paint between them.
- A quick action named by a `u-loading` shows it for a frame.

To show something rendered from the state instead, such as a field set at the start, split the
work in two with [events](events.md): an action that sets the field and dispatches an event the
page's JavaScript answers after the next paint
(`requestAnimationFrame(() => setTimeout(fn, 0))`), and an action listening for the answer that
does the work.

## Offline

```html
<p u-offline>You're offline. Saving will fail until you're back.</p>
```

`u-offline` elements show only while the page can't reach the server, and `u-online` elements
only while it can. See [Offline](offline.md).
