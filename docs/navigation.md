# Navigation

The first visit to a page downloads and starts your components' WebAssembly. `u-navigate`
keeps it running as people move between your pages, so later pages are interactive at once.

```html
<nav>
    <a u-navigate href="/todos">Todos</a>
    <a u-navigate href="/settings">Settings</a>
</nav>
```

A `u-navigate` link fetches the next page and swaps its `<body>` in, without reloading the
wasm, `ui.js` or the runtime. The old page's components are dropped (except ones in a
[`u-persist`](#keeping-an-element) element), the new page's are started from the state the
server rendered into them, and back and forward work.

## What happens on a click

1. `ui.js` fetches the link's URL as a normal `GET`, with an `X-Unscripted-Navigate: 1` header
   your own handlers can look at. Redirects are followed, and the address bar shows where they
   ended.
2. If the answer isn't HTML, or the request fails (offline, for one), the browser goes to the
   URL the ordinary way, with a full load.
3. The new `<body>` replaces the old one. Elements in the new `<head>` that the page doesn't have
   yet are added, and the title follows. The old page's `<style>` and `<link rel="stylesheet">`
   elements that the new page doesn't have are removed; ones a script added are left, and so
   are scripts.
4. Scripts in the new body run, except ones whose `src` is already loaded: `ui.js` and the wasm
   aren't started twice. Inline scripts do run again on each visit, so a listener an inline
   script adds to `window` is added again each time.
5. The page scrolls to the top, or to the URL's `#hash`, and the new page's components start.

Links are left to the browser when they go to another origin, have a `target` other than
`_self`, or are clicked with a modifier key or a button other than the left one.

Back and forward fetch the page again, as a click would. The component state of the page you
left isn't kept: it starts again from what the server renders.

The socket, with [`Ui::new().socket()`](websockets.md), stays open across pages, and the new
page's components subscribe to their topics on it.

## From an action

```rust
#[actions]
impl Search {
    pub fn open(&mut self, id: u64) {
        unscripted_ui::navigate(&format!("/results/{id}"));
    }
}
```

`unscripted_ui::navigate(url)` does what a `u-navigate` link does. The page's own JavaScript
can do the same with `Unscripted.navigate('/results/3')`.

## Redirecting

```rust
pub async fn save(&mut self) -> Result<(), ServerError> {
    let id = save_post(self.form.clone()).await?;
    unscripted_ui::redirect(&format!("/posts/{id}"));
    Ok(())
}
```

`unscripted_ui::redirect(url)` sends the browser to the URL with a full page load, which
starts the wasm again. Use `navigate` to keep it running.

Both work in **actions**, which run in the browser, at once, and in **`#[server]` functions**,
where they go back with the answer and the page follows them when it arrives, as Livewire's
`$this->redirect()` does. If both are called, the last one counts.

## Keeping an element

```html
<input u-persist="scratch" placeholder="I stay across pages">

<div u-persist="player">
    <audio src="/radio.mp3" controls></audio>
</div>
```

An element with `u-persist="name"` is moved, as it is, into the next page in place of that
page's element with the same `u-persist` name. The audio keeps playing, and what was typed in
the input stays. If the next page has no element with that name, it's dropped.

A component inside a `u-persist` element keeps running across the change, with its state as it
was, while the new page's other components start from what the server rendered.
