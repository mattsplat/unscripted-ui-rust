# Security

A component runs in the user's browser, so treat it as you would JavaScript: the user can read
all of it and change any of it. Your `#[server]` functions are the boundary, and each one is a
public endpoint.

## State is visible and editable

Everything in the component's struct reaches the browser, private fields included:

- The server writes the whole state into the page as JSON (`u-data`), where "view source" shows
  it.
- In the browser, the state is in the wasm's memory and is passed to `ui.js` as JSON on every
  render.
- The user can change any of it: by editing `u-data` before the wasm starts, or by adding
  `u-on:click="$set('price', 0)"` to any element with the browser's developer tools.

So a field is never proof of anything. A `user_id`, `is_admin` or `price` field is what the user
says it is. When a server function needs such a value, take it as an argument and check it
against what the server knows.

The compiled wasm is public too: anyone can download `/app.wasm` and read the strings and logic
in it. Code that only runs on the server (the bodies of `#[server]` functions, `mount` hooks,
and anything under `#[cfg(not(target_arch = "wasm32"))]`) isn't in it.

## Every server function is an endpoint

Anyone can call any `#[server]` function, with any arguments, whatever your template does. The
call is a `POST` to `/unscripted/call` (or a message on the socket) naming the function, and
it's easy to send by hand. Treat each one as a controller action that takes user input:

- **Check who's asking.** `unscripted_ui::request()` is the request, with the session and user.
- **Check what they may do** with this record, not just that they're logged in.
- **Validate every argument.** Laravel's validation converts with `?`; `unscripted_ui::validate`
  names errors by their path in the component (see [Forms](forms.md)).
- **Return only what this user may see.** What a server function returns goes to the browser.

```rust
#[server]
pub async fn rename(id: u64, title: String) -> Result<Note, ServerError> {
    use laravel::prelude::*;
    let Some(user) = unscripted_ui::request().user::<User>().await? else {
        return Err(ServerError::new(401, "Log in first."));
    };
    let note = Note::find(id).await?;
    if note.user_id != user.id {
        return Err(ServerError::new(403, "That isn't your note."));
    }
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 100 {
        return Err(ServerError::invalid("title", "Give it a title, under 100 characters."));
    }
    Ok(note.rename(title).await?)
}
```

The demo's encrypted chat shows another way to know who's calling without a login: joining hands
back a random token, and every later call must bring it.

Arguments that don't fit the function's types are refused with a `422` before your code runs,
and a missing one is `null`, which only an `Option` accepts. A Laravel error with a `5xx` status
reaches the browser as "Server Error" unless `APP_DEBUG` is on; a `ServerError` you make yourself
is sent as you wrote it, so keep internal details out of its message.

## Mount hooks

A [lazy component](server-rendering.md#lazy-components) is mounted through a built-in server
function, with the props the browser sends. Lazy children can appear wherever a template puts
them, in the browser too, so the server can't know which ones a page really has: anyone can ask
it to mount any component with any props, and get back the state its `mount` hook makes. Treat
every `mount` hook as you would a `#[server]` function:

- Check in `mount` what you'd check in a server function, using `unscripted_ui::request()`. The
  page's query string comes with the call, for `#[url]` fields, and is user input.
- Don't let `mount` load data the props choose without checking that the user may see it.

## CSRF

Calls go to `POST /unscripted/call` in the `web` group, so Laravel's CSRF protection applies.
`ui.js` sends the token as `X-CSRF-TOKEN` from a `<meta name="csrf-token">` tag if the page has
one, or else as `X-XSRF-TOKEN` from the `XSRF-TOKEN` cookie, which the middleware sets. The same
goes for `/unscripted/changes` and `/unscripted/upload`.

A `419` (the session expired) asks the user to reload the page.

The [socket](websockets.md) has no token. The handshake is accepted only from your app's own
`Origin`, so another site can't open a socket with your user's cookies.

## Over the socket

Calls over the socket run with the request from its handshake: the session as it was when the
page connected. Someone who logs out in another tab stays logged in on an open socket until it
reconnects, and session changes made in a call aren't saved. No middleware runs per call, so a
rate limit on the `web` group applies to the handshake, not to each call. See
[WebSockets](websockets.md#whos-calling).

## Topics

Anyone can listen to a public topic: polling learns when it changed, and the socket hears
everything `publish`ed on it.

- `changed` sends only the topic's name. Each page then fetches through its own server call, so
  your checks there still apply.
- `publish` sends data. Publish only what anyone may see on a public topic, or make the topic
  private with `Ui::private(pattern, check)`, whose check runs for each page that listens (see
  [Live updates](live-updates.md#private-topics)).

Topic names come from component state, so they're user input too: a page can ask for any topic
name it likes.

## Escaping and `|safe`

Templates escape every value, as Laravel's views do: `{{ comment }}` with `<script>` in it shows
the text. MiniJinja's `|safe` filter turns that off:

```html
<article>{{ preview|safe }}</article>
```

Use `|safe` only for HTML your own code made, from input it has cleaned. The demo's Markdown
editor renders its preview with `|safe` because its renderer turns raw HTML in the source into
text and drops links with schemes other than `http`, `https` and `mailto`. Never put `|safe` on a
field another user could have written, such as a comment loaded from the database.

Values written into attributes are escaped too, but an escaped value can still be a
`javascript:` URL in an `href`. Check addresses that come from users.

## Secrets

Secrets belong on the server: API keys, other users' data, anything the user mustn't read.

- **Keep them in server-only code.** Read keys inside `#[server]` functions, from config or the
  environment, and keep server-only modules under `#[cfg(not(target_arch = "wasm32"))]`, as the
  examples' `mod server` does. A constant at the top of your crate is compiled into the wasm.
- **Never put them in state.** Component state is in the page's HTML and passed to JavaScript on
  every render.
- **Browser-side secrets go in a `thread_local!`.** Something the browser makes and must keep
  from the page, such as the encrypted chat's private key, can live in a `thread_local!` in
  your crate: it stays in the wasm's memory, outside the state, and isn't rendered or sent
  anywhere. It's gone on reload.

```rust
thread_local! {
    /// This tab's secret key: never in the component's state.
    static SECRET: RefCell<Option<SecretKey>> = const { RefCell::new(None) };
}
```

A `thread_local!` hides a value from the page's HTML and JSON, not from the user: they can still
inspect the wasm's memory with developer tools. It keeps a secret from the server and from other
scripts' casual reach, not from the person at the keyboard.

## Uploads

`POST /unscripted/upload` accepts files from anyone who passes the `web` middleware, and keeps
them in `unscripted-tmp/` on the default disk until a server function stores them; ones not
stored within a day are deleted as later uploads come. Consider a rate limit on the route. A
server function can trust an `Upload`'s `verified_size()` and `verified_content_type()`, which
come from an encrypted token only the server can open, but not its `name`, `size` and
`content_type` fields, which the browser sends. The token works only in the session that
uploaded the file. See [File uploads](file-uploads.md).
