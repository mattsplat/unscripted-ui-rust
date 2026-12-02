# Forms

Inputs bind to fields with `u-model`, and typing changes the component in the browser with no
request. Validation is plain Rust: one function can check a form as it's typed, in the browser,
and again on the server, and the server's verdict shows under the same fields.

## Binding inputs

`u-model` ties an input to a field both ways: the input shows the field, and changing the input
writes the field back and renders the component again.

```html
<input u-model="title">
<textarea u-model="body"></textarea>
<input type="checkbox" u-model="done">               {# a bool #}
<input type="checkbox" u-model="tags" value="red">   {# a Vec<String>: adds or removes "red" #}
<input type="radio" u-model="size" value="s">        {# the chosen value #}
<select u-model="country">...</select>
<select multiple u-model="langs">...</select>        {# a Vec<String> #}
<input u-model="form.title">                         {# a path into a struct #}
<input u-model="items.2.name">                       {# a path into a Vec #}
```

Text inputs and textareas write on every keystroke. Checkboxes, radios and selects write when
they change.

- **A checkbox** writes a `bool`, unless the field holds a list, in which case it adds or removes
  its `value`. The values are strings, so the field is a `Vec<String>`.
- **A path** reaches into nested structs, maps and `Vec`s. A path past the end of a `Vec` is
  ignored.
- **A value the field can't take**, such as text for an `i64`, is refused: the console says so,
  the field keeps its value, and the input is put back to match it.
- **Any field the struct serializes can be written**, `pub` or not, by `u-model` or by the page's
  own scripts. The state belongs to the user: treat it as input. See [Security](security.md).
- Browsers refill inputs when a page is reloaded, after the component has filled them. Put
  `autocomplete="off"` where that matters.

| Modifier | Writes |
|---|---|
| `u-model.lazy` (or `.blur`) | When the field is left, not on each keystroke |
| `u-model.number` | A number: `"4.5"` becomes `4.5`, and an empty input `null`, so use an `Option` |
| `u-model.boolean` | A bool: `"true"` and `"1"` are true, anything else false |

Modifiers combine: `u-model.lazy.number`. While you type in a `.number` input, what you've typed
is left as it is while it means the field's value, so `4.` stays `4.` until you type the `5`.
For free text that should be a number, bind a `String` and check it, so `abc` gets a message
rather than being refused.

There's no `.debounce`: a write costs no request. To call the server as someone types, as a live
search does, call it from the [`updated` hook](lifecycle-hooks.md#updated), with `.lazy` if once
per field is enough.

## Submitting

```html
<form u-on:submit.prevent="save">
    <input u-model="form.title" autocomplete="off">
    <input u-model="form.email" type="email" autocomplete="off">
    <button>Save</button>
    <span u-loading="save">Saving…</span>
</form>
```

```rust
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct ContactForm {
    pub title: String,
    pub email: String,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "templates/contact.html")]
pub struct Contact {
    pub form: ContactForm,
    saved: bool,
}

#[actions]
impl Contact {
    pub async fn save(&mut self) -> Result<(), ServerError> {
        store_contact(self.form.clone()).await?;
        self.form = ContactForm::default();
        self.saved = true;
        Ok(())
    }
}

#[server]
pub async fn store_contact(form: ContactForm) -> Result<(), ServerError> {
    // ...save it
    Ok(())
}
```

`.prevent` stops the browser's own submit. The form's values are already in the component, so
the action reads them from `self`.

## Locked while busy

While an action started by a form's `submit` runs, the form's text fields are made read-only
and its buttons, checkboxes, radios and selects disabled, so it can't be sent twice or changed
halfway. They're put back as they were when the action ends: a field the page had disabled stays
disabled.

- Only a `submit` locks a form. A `u-on:click` on a button doesn't.
- An action that doesn't wait on the server finishes before the browser paints, so its lock is
  never seen, unless a `u-loading` names it (see
  [Loading states](loading-states.md#work-in-the-browser-that-takes-a-while)).

## Validation in the browser

A validator is a plain function, compiled into both builds. Errors are a map from the field's
`u-model` path to its messages, in a `ServerError`:

```rust
use std::collections::BTreeMap;

pub fn check(form: &ContactForm) -> Result<(), ServerError> {
    let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if form.title.trim().is_empty() {
        errors.entry("form.title".into()).or_default().push("Give it a title.".into());
    }
    if !form.email.contains('@') {
        errors.entry("form.email".into()).or_default().push("That doesn't look like an email address.".into());
    }
    if errors.is_empty() {
        return Ok(());
    }
    Err(ServerError { status: 422, message: "The form has errors.".into(), errors })
}
```

Run it in the `updated` hook to check as people type, and in the action before calling the
server:

```rust
#[actions]
impl Contact {
    /// In the browser, after each `u-model` change.
    fn updated(&mut self, _field: &str) -> Result<(), ServerError> {
        check(&self.form)
    }

    pub async fn save(&mut self) -> Result<(), ServerError> {
        check(&self.form)?; // stops here, with no request
        store_contact(self.form.clone()).await?;
        self.form = ContactForm::default();
        Ok(())
    }
}
```

An action or hook that returns a `ServerError` with field errors shows them with
[`error("field")`](#showing-errors). This shows every field's messages as soon as one field is
typed in. To show only the fields someone has touched, keep your own map of messages in the
state and show that instead, as the demo's signup form does.

## Validation on the server

The server checks again, because what the browser sends is the user's to change. Call the same
function, then add what only the server knows:

```rust
#[server]
pub async fn store_contact(form: ContactForm) -> Result<(), ServerError> {
    check(&form)?;
    if email_is_taken(&form.email).await? {   // your own check
        return Err(ServerError::invalid("form.email", "That address is already on the list."));
    }
    // ...save it
    Ok(())
}
```

`ServerError::invalid(field, message)` is a `422` with one message for one field. The error comes
back to the action, `?` passes it on, and the message shows under the field.

### With Laravel's validator

`unscripted_ui::validate(&form, "form")` runs Laravel for Rust's rules on a struct, and names
each error by its path in the component (`form.email`), so it shows under the input bound to
`form.email`. The `Validate` derive comes from Laravel, which only the server build has, so put
it and the rules behind `cfg_attr`:

```rust
#[derive(Serialize, Deserialize, Clone, Default)]
#[cfg_attr(not(target_arch = "wasm32"), derive(laravel::validation::Validate))]
pub struct ContactForm {
    #[cfg_attr(not(target_arch = "wasm32"), validate(required, max_length(100)))]
    pub title: String,
    #[cfg_attr(not(target_arch = "wasm32"), validate(required, email))]
    pub email: String,
}

#[server]
pub async fn store_contact(form: ContactForm) -> Result<(), ServerError> {
    unscripted_ui::validate(&form, "form").await?;
    // ...save it
    Ok(())
}
```

`validate` exists only in the server build. Laravel's own validation errors, passed on with `?`,
become a `422` with their field errors too, named as Laravel names them.

## Showing errors

```html
<input u-model="form.email" autocomplete="off">
{% if error("form.email") %}<p class="error">{{ error("form.email") }}</p>{% endif %}
```

`error("field")` is the field's first message, or nothing. Every message is in `errors`, a map
the template also gets: `{% for message in errors["form.email"] %}`. So a component can't have a
field of its own called `error` or `errors`.

When errors change:

- **Typing in a field clears that field's errors** (and those of paths under it: setting `form`
  clears `form.email`), since the user is fixing it. Other fields' errors stay, the server's
  included.
- An action, or the `updated` hook, that fails with field errors **replaces** them all.
- An action that **succeeds clears them all**. An `updated` hook that succeeds leaves them as
  they are.
- An action that fails without field errors (a `500`, or offline) clears them too. An `updated`
  hook that does leaves them.

Errors live in the browser, beside the state but not in it. [Tests](testing.md) see them with
`assert_has_errors("form.email")` and `assert_has_no_errors()`.

## File inputs

A `u-model` file input uploads as soon as a file is chosen. See [File uploads](file-uploads.md).
