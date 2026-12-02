# Live updates

When data changes on the server, every page showing it can catch up: one person posts a message,
and everyone in the room sees it. There are two ways, as in the PHP package: `changed`, which
tells pages to fetch again, and `publish`, which sends them the data itself.

## Telling pages something changed

Mark an action `#[on(changed = "topic")]`, and call `unscripted_ui::changed("topic")` on the
server after changing what it shows:

```rust
use unscripted_ui::{Component, ServerError, actions, server};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/chat.html")]
pub struct Chat {
    pub room: String,
    pub draft: String,
    pub messages: Vec<Message>,
}

#[actions]
impl Chat {
    pub async fn send(&mut self) -> Result<(), ServerError> {
        self.messages = post(self.room.clone(), self.draft.clone()).await?;
        self.draft.clear();
        Ok(())
    }

    /// Someone else posted in this room: fetch the messages again.
    #[on(changed = "rooms.{room}")]
    pub async fn reload(&mut self) -> Result<(), ServerError> {
        self.messages = history(self.room.clone()).await?;
        Ok(())
    }
}

#[server]
pub async fn post(room: String, text: String) -> Result<Vec<Message>, ServerError> {
    store(&room, text)?;
    unscripted_ui::changed_to_others(format!("rooms.{room}"));
    Ok(messages_in(&room))
}

#[server]
pub async fn history(room: String) -> Result<Vec<Message>, ServerError> {
    Ok(messages_in(&room))
}
```

- **The message only names the topic, never the data.** Each page runs its own `#[server]`
  call to fetch what it shows, so the checks in that function apply to each viewer.
- **`changed` works anywhere on the server** in the process that serves the pages: a
  `#[server]` function, a controller, a `mount` hook, a task it spawns.
- **`changed_to_others`** leaves out the socket that made the current call, which has its
  answer already. Pages that poll all hear it, the caller's included.
- It works with both transports: by [polling](#how-pages-hear-about-it), or pushed over the
  [socket](websockets.md).

## Topics with fields

A topic in `#[on(...)]` may name fields of the component's state in braces: `rooms.{room}`, or
a path such as `rooms.{room.id}`. Each component fills them from its own state, so two chats on
different rooms listen to different topics. When the field changes, the component listens to the
new topic after its next render. A field that isn't there leaves that part empty.

On the server you build the same string yourself: `format!("rooms.{room}")`.

## Sending the data itself

For what changes too often to fetch again, such as players' positions or a shared document's
edits, send the data with `publish`:

```rust
#[actions]
impl Editor {
    /// Another page's edit, pushed by the server: merge it here.
    #[on(push = "docs.{joined}")]
    pub fn heard(&mut self, update: String) {
        self.merge(&update);
    }
}

#[server]
pub async fn sync(room: String, update: String) -> Result<(), ServerError> {
    merge_into_room(&room, &update)?;
    unscripted_ui::publish_to_others(format!("docs.{room}"), update);
    Ok(())
}
```

Every page whose component listens to that topic calls the action with the data as its
argument, then renders. The data is any `Serialize` value, and the action's argument any type it
deserializes into.

- **It needs [`Ui::new().socket()`](websockets.md).** There's nothing to poll. Without the
  socket, `publish` does nothing, and the browser console warns when a component listens with
  `push`.
- **What's published while a page is offline is lost.** To catch up, also listen with
  `#[on(changed = ...)]`, or fetch what was missed in an `#[on("online")]` action, as the
  demo's editor does (see [Offline](offline.md)).
- **`publish_to_others`** leaves out the socket that made the current call.
- **Public topics can be heard by anyone** who opens a socket to your app. Publish only what
  anyone may see, or make the topic [private](#private-topics).

## How pages hear about it

The page tells `ui.js` which topics its components listen to, after every render that changes
them. Then:

| | Polling (`Ui::new()`) | Socket (`Ui::new().socket()`) |
|---|---|---|
| `changed` reaches a page | at its next poll | at once |
| `publish` reaches a page | never | at once |
| A page that was offline | hears at its next poll that the topic changed | runs every `#[on(changed)]` action once it reconnects, in case it missed something |

**Polling.** Every 5 seconds (`Ui::new().poll(2000)` for 2), a page with `changed` listeners
sends `POST /unscripted/changes` with each topic and the version it last saw. The server keeps a
counter per topic, which `changed` adds one to, and answers with the current ones. Where a
version moved, the page's listeners run. A page doesn't poll while its tab is hidden. The page
also carries how far the counters had got when it was rendered, so its first poll for a topic
runs the listeners if the topic changed since then: a change between the render and the first
poll isn't missed. The counters are kept in memory, so after a restart the topics that had
changed look different to open pages, and their listeners run once.

**The socket.** The page sends its topics up the socket, and the server pushes each `changed`
and `publish` to the sockets listening to that topic.

## Private topics

A topic is public unless it matches a pattern you've made private. Give `Ui::private` a pattern,
with `{name}` for a part that varies, and a check that says whether this page may listen:

```rust
providers.add(
    unscripted_ui::Ui::new().socket().private("orders.{order}", |request, params| async move {
        let Ok(Some(user)) = request.user::<User>().await else { return false };
        Order::find(params["order"].parse().unwrap_or(0)).await.is_ok_and(|order| order.user_id == user.id)
    }),
);
```

- The check gets the request (over the socket, the socket's handshake, with its session) and the
  pattern's parameters by name. It runs on each poll, and on the socket each time the page sends
  its topics.
- A pattern matches a topic part by part, split at dots: `orders.{order}` matches `orders.42`
  but not `orders.42.items`. The first pattern that matches decides.
- A refused topic is left out without an error: the page just never hears it.
- On the socket, the answer holds until the page next sends its topics (when its components'
  topics change, or it reconnects). Someone who loses access keeps hearing the topic until then.

## Limits

- **One process.** `changed` and `publish` reach the pages connected to, or polling, this server
  process. With several servers behind a load balancer, each one's pages only hear what that
  server sends. A shared bus, such as Redis, isn't there yet. The same goes for `changed` called
  from another process, such as a separate queue worker or console command.
- **No delivery guarantee.** A `publish` sent while a page is offline doesn't reach it later.
- **The topic's version is per process and in memory,** as above.
