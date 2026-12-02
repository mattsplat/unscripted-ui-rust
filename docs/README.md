# Unscripted components for Laravel for Rust

Reactive components written in Rust and Jinja templates, in the style of Livewire, with one big
difference: **the component runs in the browser.** Your components crate is compiled to
WebAssembly, so a click, a keystroke or a re-render needs no request, and keeps working
offline. Only the functions you mark `#[server]` run on your Laravel app, and the browser calls
them like any other async function.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, actions};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/counter.html")]
pub struct Counter {
    pub count: i64,
}

#[actions]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
```

```html
<section>
    <button u-on:click="increment">+</button>
    <span>{{ count }}</span>
</section>
```

The same crate is also compiled natively, into your server. There it renders each page's first
HTML with the same templates, runs `mount` hooks, and runs the `#[server]` functions the browser
calls. One small script, `ui.js`, wires up the page: `u-*` attributes, updating the HTML, and
talking to the server over HTTP or a WebSocket.

## Getting started

- [Quickstart](quickstart.md): a counter, then a todo list saved on the server, in ten minutes.
- [Installation](installation.md): the crates, the two builds, the app's setup and the page's scripts.
- [Coming from Livewire](coming-from-livewire.md): what's the same, what's different, and why.

## Essentials

- [Components](components.md): the struct, the template, and putting a component on a page.
- [Properties](properties.md): state, props from the page, the query string, and what the browser can see.
- [Actions](actions.md): methods the page calls, events and their modifiers.
- [Server functions](server-functions.md): `#[server]`, errors, and what runs where.
- [Forms](forms.md): binding inputs, and validation in the browser and on the server.
- [Events](events.md): components talking to each other, and to the page's JavaScript.
- [Lifecycle hooks](lifecycle-hooks.md): `mount` on the server, `updated` in the browser.
- [Nested components](nested-components.md): children with their own state, and reactive props.

## Features

- [Loading states](loading-states.md): showing that something's waiting on the server.
- [Polling](polling.md): refreshing on a timer, and loading once a component appears.
- [File uploads](file-uploads.md): uploads kept safe until a server function stores them.
- [Streaming](streaming.md): text from the server as it's made, such as an AI reply.
- [Navigation](navigation.md): moving between pages without reloading the WebAssembly.
- [Live updates](live-updates.md): `changed` and `publish`, and every open page keeping up.
- [Server rendering](server-rendering.md): pages, layouts, and lazy components.
- [WebSockets](websockets.md): one two-way socket instead of POSTs and polling.
- [Offline](offline.md): what keeps working without a network, and how to tell.

## Advanced

- [Security](security.md): what the browser can see and call, and how to lock it down.
- [Testing](testing.md): driving components natively, with their server functions.
- [How it works](how-it-works.md): the two builds, rendering, morphing, and the limits that follow.

## Reference

- [Template attributes](reference.md#template-attributes)
- [Rust macros and attributes](reference.md#rust-macros-and-attributes)
- [Functions](reference.md#functions)
