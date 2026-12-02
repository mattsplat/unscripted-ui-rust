# WebSockets

By default each `#[server]` call is a `POST`, and pages poll to hear what changed. Turn on the
socket, and each page keeps one two-way WebSocket to your app instead: calls go up it, and
`changed`, `publish` and streamed text come down it as they happen.

## Setting it up

```rust
.with_providers(|providers| {
    providers.add(unscripted_ui::Ui::new().socket());
})
```

That's all. The socket is served by your app itself, on `GET /unscripted/socket` in the `web`
group: there's no separate server to run. `{{ unscripted_scripts("/app.wasm") }}` tells `ui.js`
to use it, and the page connects when the wasm starts.

The `POST` routes stay up either way: `/unscripted/call` for calls made while the socket isn't
open, `/unscripted/changes`, and `/unscripted/upload`, since uploads always go as a `POST`.

## Socket or HTTP

| | `Ui::new()` (default) | `Ui::new().socket()` |
|---|---|---|
| `#[server]` calls | one `POST` each | over the socket (a `POST` while it's down) |
| [`changed(topic)`](live-updates.md) reaches pages | at their next poll, every 5 s (`.poll(ms)`) | at once |
| [`publish(topic, data)`](live-updates.md#sending-the-data-itself) | not available | at once |
| [Streamed text](streaming.md) | all at once, just before the answer | as it's sent |
| Who's calling | each `POST`'s own request and session | the handshake's request and session |
| CSRF | the token on each `POST` | the `Origin` check on the handshake |
| Going offline is noticed | when a call or poll fails, or the browser says so | when the socket closes |
| Server cost | a request per call and per poll | one open connection per page |

## What goes over it

Messages are JSON text, one per frame.

- **Up:** the topics the page listens to, `{"subscribe": ["rooms.lobby", ...]}`, sent when it
  connects and whenever its components' topics change; and calls,
  `{"id": 7, "call": "components::chat::post", "args": [...]}`.
- **Down:** answers, `{"id": 7, "ok": ...}` or `{"id": 7, "err": {"status", "message", "errors"}}`;
  streamed text, `{"id": 7, "stream": {"to": "answer", "text": "..."}}`; and topics,
  `{"changed": "rooms.lobby"}` or `{"push": "docs.lobby", "data": ...}`.

Each call runs in a task of its own on the server, so a slow one doesn't hold up the others on
the same socket, and answers can come back in any order. A component still runs one action at a
time (see [How it works](how-it-works.md#actions-one-at-a-time)).

## Who's calling

The handshake is a normal `GET` that goes through the `web` middleware, so it has the session
and the logged-in user. Every call over that socket runs with that request:
`unscripted_ui::request()` returns it.

- **It's the session as it was when the page connected.** Logging in or out elsewhere doesn't
  change the socket's user until the page reconnects (a reload, or a dropped connection).
- **Session changes made in a call over the socket aren't saved.** Do logins and other session
  writes in ordinary routes, or with the HTTP transport.
- **No middleware runs per call.** What the `web` group does for each request, such as rate
  limiting, happened once, for the handshake.

## Origin check

Browsers send cookies with a WebSocket handshake from any site, and CSRF tokens don't cover
it. So the server only accepts a handshake whose `Origin` header is your app's own origin, and
answers others with a `403`. A page on another site can't open a socket as your user.

If your app is reached through a proxy, make sure the origin the app sees is the one the browser
uses (scheme, host and port), or every handshake is refused.

## Reconnecting

When the socket closes, `ui.js` tries again after half a second, then waits twice as long each
time, up to 5 seconds between tries. Meanwhile:

- **Calls waiting for an answer fail** with a `ServerError` whose `is_offline()` is true. The
  server may still have finished one, so make calls that are safe to repeat, or check before
  repeating.
- **New calls go as `POST`s** while the socket is down, and fail the same way if the server
  can't be reached.
- **The page is offline:** `u-offline` elements show and `#[on("offline")]` actions run.

When it's back, the page sends its topics again, `#[on("online")]` actions run, and every
`#[on(changed = ...)]` action runs once, in case it missed something. What was `publish`ed in
between is lost.

## When a page leaves

A server function called over the socket can ask to hear when that page's socket closes, with
`unscripted_ui::on_disconnect`: the page was closed or reloaded, went offline, or navigated away
without `u-navigate`. Use it to undo what the call set up for that page, such as its place in an
online list:

```rust
#[server]
pub async fn join(room: String, name: String) -> Result<(), ServerError> {
    server::add_member(&room, &name);
    unscripted_ui::changed(format!("rooms.{room}"));
    unscripted_ui::on_disconnect(move || {
        server::remove_member(&room, &name);
        unscripted_ui::changed(format!("rooms.{room}"));
    });
    Ok(())
}
```

- **It runs once, when the socket closes,** on the server, in the socket's task: keep it quick,
  and spawn anything slow. Register as many as you like; they run in order. If the socket closed
  while the call ran, it runs at once.
- **Over a `POST` there's no connection to watch.** With `Ui::new()`, or for a call sent while
  the socket was down, the cleanup is dropped without running, and `on_disconnect` returns
  `false` (`true` when it will run). So expire what pages set up some other way too, such as with
  a ping and a timeout, unless the app always uses the socket.
- **A page that reconnects is a new socket.** Its cleanups ran when the old one closed, so set up
  again in an `#[on("online")]` action.
- A connection that drops silently closes only when the server notices, which can take a while
  (see the limits below).

## Private topics

Topics matching a pattern given to `Ui::private` are heard only when your check says so:

```rust
Ui::new().socket().private("orders.{order}", |request, params| async move {
    let Ok(Some(user)) = request.user::<User>().await else { return false };
    Order::find(params["order"].parse().unwrap_or(0)).await.is_ok_and(|order| order.user_id == user.id)
})
```

On the socket, the check runs with the handshake's request each time the page sends its topics,
and a refused topic isn't sent to that socket. See
[Live updates](live-updates.md#private-topics).

## Limits

- **One process.** `changed` and `publish` reach the sockets connected to this server process.
  Behind a load balancer with several servers, each one's pages only hear that server. There's
  no shared bus yet.
- **A deploy closes every socket.** Pages reconnect by themselves, to the new code, while their
  wasm is still the old build until they reload.
- **No heartbeat.** A connection a proxy or network drops silently may not close at once; set
  your proxy's idle timeout with long-lived connections in mind.
