# Streaming

A `#[server]` function can send text to the page while it runs, which suits text that takes a
while to make, such as a reply from a language model. `unscripted_ui::stream("name", text)` adds
the text to the calling component's `u-stream="name"` element.

```rust
#[actions]
impl Lab {
    pub async fn ask(&mut self) -> Result<(), ServerError> {
        self.answer = answer().await?;
        Ok(())
    }
}

#[server]
pub async fn answer() -> Result<String, ServerError> {
    let mut whole = String::new();
    for word in ["Streaming ", "one ", "word ", "at ", "a ", "time."] {
        unscripted_ui::stream("answer", word);
        whole.push_str(word);
    }
    Ok(whole)
}
```

```html
<div>
    <button u-on:click="ask">Ask</button>
    <p u-stream="answer">{{ answer }}</p>
</div>
```

The function returns the whole text as well, and the action keeps it in the state: when the
action ends, the component renders, and what the template renders replaces what was streamed.

## How the text arrives

- **Over the socket**, with `Ui::new().socket()`, each `stream` call is sent at once, and the
  text appears as it's made.
- **Over `POST`s**, with `Ui::new()`, the text is kept until the function returns and comes with
  its answer. It's added just before the action gets the answer, and the render follows, so the
  reply appears all at once. For text people should see arrive, use the
  [socket](websockets.md).
- A call over a `POST` is also held to Laravel for Rust's request timeout, 30 seconds unless the
  app changes it. A slow reply past that fails with a `503`, shown in a panel over the page.
- The text goes only to the calling component's own `u-stream` elements with that name, not to
  its children or other components. It's added as plain text, not HTML, so markup such as
  Markdown shows as written until the final render.
- In [tests](testing.md) and `mount` hooks, `stream` does nothing. Anywhere else outside a
  `#[server]` function it does nothing too, and the server's log says so.

## Keeping the streamed text

The element's text is replaced each time the component renders, by whatever the template has
there. So keep the final text in the state, as above, or render it somewhere else and leave the
`u-stream` element empty in the template, so it's empty again for the next call.

The text is added to what the element already shows. In the first example, asking a second time
adds to the last answer until the new one renders. An empty `u-stream` element, as below,
avoids that.

## An AI reply

A chat with a model: the question shows at once, and the reply streams in below it.

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Turn {
    pub mine: bool,
    pub text: String,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/assistant.html")]
pub struct Assistant {
    pub prompt: String,
    turns: Vec<Turn>,
}

#[actions]
impl Assistant {
    /// Shows the question, then asks for the reply in an action of its own.
    pub fn ask(&mut self) {
        let prompt = std::mem::take(&mut self.prompt);
        if prompt.trim().is_empty() {
            return;
        }
        self.turns.push(Turn { mine: true, text: prompt });
        unscripted_ui::dispatch_to::<Assistant>("assistant:reply", ());
    }

    #[on("assistant:reply")]
    pub async fn reply(&mut self) -> Result<(), ServerError> {
        let text = write_reply(self.turns.clone()).await?;
        self.turns.push(Turn { mine: false, text });
        Ok(())
    }
}

#[server]
pub async fn write_reply(turns: Vec<Turn>) -> Result<String, ServerError> {
    let mut reply = model::reply(&turns).await?; // your own model client
    let mut whole = String::new();
    while let Some(chunk) = reply.next_chunk().await? {
        unscripted_ui::stream("reply", &chunk);
        whole.push_str(&chunk);
    }
    Ok(whole)
}
```

```html
<section>
    {% for turn in turns %}
        <p class="{{ 'mine' if turn.mine else 'theirs' }}">{{ turn.text }}</p>
    {% endfor %}
    <p class="theirs" u-stream="reply"></p>
    <form u-on:submit.prevent="ask">
        <input u-model="prompt" autocomplete="off">
        <button>Send</button>
        <span u-loading="reply">Thinking…</span>
    </form>
</section>
```

- **Why two actions.** A component renders when an action ends, so if one action pushed the
  question and waited for the reply, the question wouldn't show until the reply was done. `ask`
  ends at once, and renders the question; the event it dispatches starts `reply` straight after.
  It reaches every `Assistant` on the page, so with more than one, put an id in the payload.
- **The `u-stream` element is empty in the template.** The reply streams into it, and when
  `reply` ends, the render empties it and shows the reply as the last turn.
- `u-loading="reply"` shows while the model writes. Typing meanwhile shows in the input, and
  reaches the state when `reply` is done.
