# File uploads

A file input with `u-model` uploads its file as soon as it's chosen. The field gets an `Upload`,
a receipt for a file waiting on the server, and a `#[server]` function then stores it.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, Upload, actions, server};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/avatar.html")]
pub struct Avatar {
    pub photo: Option<Upload>,
    saved: Option<String>,
}

#[actions]
impl Avatar {
    pub async fn keep(&mut self) -> Result<(), ServerError> {
        let Some(photo) = self.photo.clone() else { return Ok(()) };
        self.saved = Some(store_avatar(photo).await?);
        self.photo = None;
        Ok(())
    }
}

#[server]
pub async fn store_avatar(photo: Upload) -> Result<String, ServerError> {
    if photo.verified_size()? > 2_000_000 {
        return Err(ServerError::invalid("photo", "Under 2 MB, please."));
    }
    if !photo.verified_content_type()?.is_some_and(|kind| kind.starts_with("image/")) {
        return Err(ServerError::invalid("photo", "That isn't an image."));
    }
    photo.store("avatars").await
}
```

```html
<div>
    <input type="file" u-model="photo" accept="image/*">
    <span u-loading="photo">Uploading…</span>
    {% if photo %}
        <p>{{ photo.name }}, {{ photo.size }} bytes <button u-on:click="keep">Use this photo</button></p>
    {% endif %}
    {% if error("photo") %}<p class="error">{{ error("photo") }}</p>{% endif %}
    {% if saved %}<p>Saved as {{ saved }}</p>{% endif %}
</div>
```

## While it uploads

The file goes to `POST /unscripted/upload` the moment it's chosen, and `u-loading="photo"` shows
meanwhile. There's no progress percentage. When the server answers, the field is set, the
component renders, and its [`updated` hook](lifecycle-hooks.md#updated) runs with `"photo"`, so
a component can store the file straight away from there instead of waiting for a button.

An upload that fails, because the file is too large or the page is offline, shows in a panel over
the page ("The upload didn't work"), not as the field's error, and the field keeps its value.

## Afterwards

The field holds a description of the file, not the file:

```rust
pub struct Upload {
    pub token: String,                // encrypted: only the server can open it
    pub name: String,                 // "me.jpg"
    pub size: u64,                    // in bytes
    pub content_type: Option<String>, // "image/jpeg"
}
```

Use `Option<Upload>` for one file, or `Vec<Upload>` with `multiple` on the input. `name`, `size`
and `content_type` are there for the template to show. They've been through the browser, so the
user could have changed them: on the server, use the `verified_` methods below. There's no URL
for a waiting file, so the server can't give a preview.

## Taking it on the server

Pass the `Upload` to a `#[server]` function, which can read it, check it and store it:

| | |
|---|---|
| `verified_size()?` | The size in bytes, from the server's own record |
| `verified_content_type()?` | The type detected from the file's first bytes at upload, such as `image/png`; `None` for a format that isn't recognised, such as plain text |
| `bytes().await?` | The whole file, read into memory, whatever its size (the upload route limits that) |
| `store("dir").await?` | Moves it into `dir` on the default disk, under the random name it waited under, and returns the new path |
| `store_as("dir", "name").await?` | Moves it to `dir/name` on the default disk, and returns that path |

Each fails with a `ServerError`: a token this server didn't make, or one uploaded in another
session, is a `422`. Don't pass
`photo.name` to `store_as` unchecked: it's whatever the browser said.

## Limits and safety

- **The token is encrypted** with the app's key, and holds where the file waits and its real size
  and type, so a page can't point an upload at another file or change what `verified_size` says.
- **The token is tied to the session that uploaded it.** It holds the session's ID, and only a
  call in the same session can use it, over a `POST` or the socket (whose session is the
  handshake's). Someone else who gets hold of a token can't claim the file. Logging in or out
  gives the session a new ID, so an upload made before that can't be used after: upload again.
  Still check who's asking in your server function, with `unscripted_ui::request()`, as for any
  call.
- **`/unscripted/upload` takes any file of any type.** The checks belong in your server function.
- **Size.** The upload route sets no limits of its own, so Laravel for Rust's apply: a multipart
  upload of up to 16 MB in all (`LimitUploads`), and a JSON body of up to 2 MB (`LimitBody`) for
  `#[server]` calls. A larger upload fails with `413`. To allow more, raise the app's limits.
- **Waiting files are cleaned up.** They wait in `unscripted-tmp/` on the default disk, in a
  directory for the hour they came, until they're stored. Each upload deletes the directories
  more than a day old, so there's no job to schedule: an upload not stored within a day is gone.
  Consider a rate limit on `/unscripted/upload`.
- `store` moves the file, so a second `store` of the same upload fails.
- Uploading needs the network. Offline, it fails as above.

## Processing in the browser first

A component runs in the browser, so it can work on a file before anything is sent: resize a
photo, check a CSV. The demo's image editor crops, resizes and filters a photo with Rust's
`image` crate in the WebAssembly, and uploads only the result, so a phone sends kilobytes
instead of megabytes, and editing works offline.

There, the file input has no `u-model`, so nothing uploads when it's chosen. The page's
JavaScript reads the file and hands it to the component as an [event](events.md):

```html
<input type="file" id="photo" accept="image/*">
```

```js
const input = document.getElementById('photo');
input.addEventListener('change', () => {
    const file = input.files[0];
    const reader = new FileReader();
    reader.onload = () => Unscripted.dispatch('image-picked', {
        name: file.name,
        data: String(reader.result).split(',')[1], // the bytes, base64
    });
    reader.readAsDataURL(file);
});
```

```rust
#[derive(Deserialize)]
pub struct Picked {
    name: String,
    data: String,
}

#[actions]
impl ImageEditor {
    #[on("image-picked")]
    pub fn picked(&mut self, file: Picked) {
        // decode file.data, edit it, keep the result
    }

    pub async fn upload(&mut self) -> Result<(), ServerError> {
        let jpeg = edited_jpeg(); // the result, kept outside the state: see below
        self.saved = Some(save_photo(BASE64.encode(&jpeg)).await?);
        Ok(())
    }
}

#[server]
pub async fn save_photo(jpeg_base64: String) -> Result<String, ServerError> {
    let bytes = BASE64.decode(jpeg_base64).map_err(|_| ServerError::invalid("upload", "That upload wasn't readable."))?;
    if image::guess_format(&bytes).ok() != Some(image::ImageFormat::Jpeg) {
        return Err(ServerError::invalid("upload", "Only JPEG, please."));
    }
    let path = format!("photos/{}.jpg", next_photo_id().await?); // your own naming
    laravel::storage::put(&path, bytes).await?;
    Ok(path)
}
```

`BASE64` is the `base64` crate's standard engine. The server checks the bytes again, since
anyone can call `save_photo` with anything.

- The result goes as base64 in the call's JSON, which Laravel for Rust caps at 2 MB, so about
  1.4 MB of file fits. The image editor checks the size in the browser and asks for a smaller
  result before sending.
- Keep large bytes out of the component's fields. The state goes through JSON on every
  `u-model` change and every render, so the image editor keeps the decoded photo and the result
  in a `thread_local!`, and only the settings and small previews in its state.
- Long work in the browser stops the page painting until it's done. See
  [Loading states](loading-states.md#work-in-the-browser-that-takes-a-while) for showing
  "Processing…" first.
