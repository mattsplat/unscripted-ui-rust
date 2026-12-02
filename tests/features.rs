//! Polling, private topics, mounting, pages, lazy children, uploads, streaming, the test helper,
//! field errors and what server functions ask the page to do.

use laravel::http::client::Attachment;
use laravel::testing::prelude::*;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, Upload, actions, server};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/todos.html")]
pub struct Todos {
    pub title: String,
    #[url]
    pub query: String,
    #[url]
    pub page: Option<u32>,
    #[url]
    pub note: Option<String>,
    #[url]
    pub done: bool,
    pub draft: String,
    items: Vec<String>,
}

#[actions]
impl Todos {
    async fn mount(&mut self) {
        self.items = vec!["from mount".into()];
    }

    pub async fn add(&mut self) -> Result<(), ServerError> {
        self.items = add_item(self.items.clone(), self.draft.clone()).await?;
        self.draft.clear();
        unscripted_ui::dispatch("added", self.items.len());
        Ok(())
    }

    pub fn leave(&mut self) {
        unscripted_ui::redirect("/bye");
    }

    fn updated(&mut self, field: &str) {
        if field == "draft" {
            self.draft = self.draft.trim_start().to_owned();
        }
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/tag.html")]
pub struct Tag {
    label: String,
}

#[actions]
impl Tag {}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/pager.html")]
pub struct Pager {
    label: String,
    #[url]
    page: Option<u32>,
}

#[actions]
impl Pager {}

#[server]
pub async fn add_item(mut items: Vec<String>, item: String) -> Result<Vec<String>, ServerError> {
    if item.is_empty() {
        return Err(ServerError::invalid("draft", "Say what to add."));
    }
    unscripted_ui::stream("log", format!("adding {item}"));
    unscripted_ui::changed("todos");
    items.push(item);
    Ok(items)
}

#[server]
pub async fn upload_size(upload: Upload) -> Result<u64, ServerError> {
    upload.verified_size()
}

#[server]
pub async fn upload_length(upload: Upload) -> Result<usize, ServerError> {
    Ok(upload.bytes().await?.len())
}

#[server]
pub async fn touch(topic: String) -> Result<(), ServerError> {
    unscripted_ui::changed(topic);
    Ok(())
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Form {
    pub username: String,
    pub email: String,
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/signup.html")]
pub struct Signup {
    pub form: Form,
    /// The paths `updated` was called with.
    seen: Vec<String>,
}

#[actions]
impl Signup {
    pub async fn submit(&mut self) -> Result<(), ServerError> {
        register(self.form.clone()).await
    }

    pub async fn finish(&mut self) -> Result<(), ServerError> {
        finish_signup().await.map(|_| ())
    }

    fn updated(&mut self, field: &str) {
        self.seen.push(field.to_owned());
    }
}

#[server]
pub async fn register(form: Form) -> Result<(), ServerError> {
    let mut error = ServerError::new(422, "The input isn't valid.");
    if form.username.len() < 3 {
        error.errors.insert("form.username".into(), vec!["Too short.".into()]);
    }
    if !form.email.contains('@') {
        error.errors.insert("form.email".into(), vec!["Not an email.".into()]);
    }
    if error.errors.is_empty() { Ok(()) } else { Err(error) }
}

#[server]
pub async fn finish_signup() -> Result<u32, ServerError> {
    unscripted_ui::dispatch("signed-up", json!({ "id": 7 }));
    unscripted_ui::dispatch_to::<Tag>("hello", ());
    unscripted_ui::navigate("/welcome");
    Ok(7)
}

/// A field that serializes as `errors`, which `derive(Component)` can't see: rendering says so.
#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/clash.html")]
pub struct Clash {
    #[serde(rename = "errors")]
    problems: Vec<String>,
}

#[actions]
impl Clash {}

fn create() -> Application {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests"))
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new().private("secret.{id}", |_, params| async move { params["id"] == "1" }));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/todos", unscripted_ui::page::<Todos>);
            });
        })
        .create()
}

fn body(update: serde_json::Value) -> serde_json::Value {
    json!({ "update": update.to_string() })
}

#[laravel::test(app = create)]
async fn a_page_mounts_with_the_query_string_and_renders_children(app: Application) {
    let html = app.get("/todos?query=milk").await.assert_ok().text();
    assert!(html.contains("<main><div u-component=\"todos\""), "{html}");
    assert!(html.contains("(1) milk"), "mount ran and #[url] read the query: {html}");
    assert!(html.contains(r##"<span u-component="tag" u-data="{&quot;label&quot;:&quot;&quot;}" u-child="#1">"##), "{html}");
    assert!(html.contains(r#"u-lazy="tag""#) && html.contains(r#"u-child="slow""#), "{html}");
}

#[laravel::test(app = create)]
async fn url_fields_read_the_query_string_into_their_type(app: Application) {
    let html = app.get("/todos?page=2&note=42&done=1&query=7").await.assert_ok().text();
    for field in ["&quot;page&quot;:2", "&quot;note&quot;:&quot;42&quot;", "&quot;done&quot;:true", "&quot;query&quot;:&quot;7&quot;"] {
        assert!(html.contains(field), "{field}: {html}");
    }
    let html = app.get("/todos?page=abc&done=0").await.assert_ok().text();
    assert!(html.contains("&quot;page&quot;:null") && html.contains("&quot;done&quot;:false"), "what doesn't fit keeps the default: {html}");
}

#[laravel::test(app = create)]
async fn a_lazy_child_mounts_through_the_server_with_the_pages_query(app: Application) {
    let html = app.get("/todos").await.assert_ok().text();
    assert!(html.contains(r#"u-lazy="pager""#), "{html}");
    let mount = |args: serde_json::Value| body(json!({ "id": 1, "call": "unscripted::mount", "args": args }));
    // The props the browser sends, as for a child that first appears in a browser render, and
    // `#[url]` fields from the page's query string.
    app.post("/unscripted/call")
        .json(mount(json!(["pager", { "label": "changed" }, "?page=3"])))
        .await
        .assert_json(json!({ "ok": { "label": "changed", "page": 3 } }));
    app.post("/unscripted/call").json(mount(json!(["nope", {}, ""]))).await.assert_json(json!({ "err": { "status": 404 } }));
}

#[laravel::test(app = create)]
async fn a_lazy_placeholder_is_html_only_when_marked_safe(app: Application) {
    let html = app.get("/todos").await.assert_ok().text();
    assert!(html.contains("><em>wait</em></div>"), "{html}");
    assert!(html.contains(">&lt;b&gt;plain&lt;/b&gt;</div>"), "{html}");
}

#[laravel::test(app = create)]
async fn the_first_poll_sees_a_change_made_since_the_page_rendered(app: Application) {
    let html = app.get("/todos").await.assert_ok().text();
    let since: u64 = html.split(r#"data-since=""#).nth(1).and_then(|rest| rest.split('"').next()).unwrap().parse().unwrap();
    let poll = || body(json!({ "topics": { "fresh.topic": 0 } }));
    let version = |response: &laravel::testing::TestResponse| response.json()["versions"]["fresh.topic"].as_u64().unwrap();
    assert!(version(&app.post("/unscripted/changes").json(poll()).await) <= since, "no change yet");
    app.post("/unscripted/call").json(body(json!({ "id": 1, "call": "features::touch", "args": ["fresh.topic"] }))).await.assert_ok();
    assert!(version(&app.post("/unscripted/changes").json(poll()).await) > since, "changed since the page rendered");
}

#[laravel::test(app = create)]
async fn polling_sees_changed_topics(app: Application) {
    let poll = |version: u64| body(json!({ "topics": { "todos": version, "secret.1": 0, "secret.2": 0 } }));
    let before = app.post("/unscripted/changes").json(poll(0)).await.json()["versions"]["todos"].as_u64().unwrap();
    app.post("/unscripted/call").json(body(json!({ "id": 1, "call": "features::add_item", "args": [[], "Milk"] }))).await.assert_ok();
    let after = app.post("/unscripted/changes").json(poll(before)).await;
    // Versions are per process, and other tests change `todos` too: it has moved on.
    assert!(after.json()["versions"]["todos"].as_u64().unwrap() > before);
    assert!(after.json()["versions"].get("secret.1").is_some(), "allowed by its check");
    assert!(after.json()["versions"].get("secret.2").is_none(), "refused by its check");
}

#[laravel::test(app = create)]
async fn streamed_text_comes_with_a_posts_answer(app: Application) {
    app.post("/unscripted/call")
        .json(body(json!({ "id": 2, "call": "features::add_item", "args": [[], "Eggs"] })))
        .await
        .assert_json(json!({ "ok": ["Eggs"], "streams": [{ "to": "log", "text": "adding Eggs" }] }));
}

#[laravel::test(app = create)]
async fn uploads_come_back_as_tokens_the_server_can_open(app: Application) {
    let _disk = laravel::storage::fake("local").unwrap();
    let response = app.post("/unscripted/upload").attach("files[]", Attachment::from_data(b"hello".to_vec(), "hi.txt")).await;
    response.assert_ok();
    let file = response.json()["files"][0].clone();
    assert_eq!(file["name"], "hi.txt");
    app.post("/unscripted/call")
        .with_cookies_from(&response)
        .json(body(json!({ "id": 3, "call": "features::upload_size", "args": [file.clone()] })))
        .await
        .assert_json(json!({ "ok": 5 }));
    let forged = json!({ "token": "made-up", "name": "x", "size": 1 });
    app.post("/unscripted/call")
        .with_cookies_from(&response)
        .json(body(json!({ "id": 4, "call": "features::upload_size", "args": [forged] })))
        .await
        .assert_json(json!({ "err": { "status": 422 } }));
    // Another session can't use it.
    app.post("/unscripted/call")
        .json(body(json!({ "id": 5, "call": "features::upload_size", "args": [file] })))
        .await
        .assert_json(json!({ "err": { "status": 422 } }));
}

#[laravel::test(app = create)]
async fn a_large_upload_can_be_read_whole(app: Application) {
    let _disk = laravel::storage::fake("local").unwrap();
    let size = 9 * 1024 * 1024;
    let response = app.post("/unscripted/upload").attach("files[]", Attachment::from_data(vec![7; size], "big.bin")).await;
    response.assert_ok();
    let file = response.json()["files"][0].clone();
    app.post("/unscripted/call")
        .with_cookies_from(&response)
        .json(body(json!({ "id": 6, "call": "features::upload_length", "args": [file] })))
        .await
        .assert_json(json!({ "ok": size }));
}

#[laravel::test(app = create)]
async fn uploads_left_waiting_for_a_day_are_deleted(app: Application) {
    let disk = laravel::storage::fake("local").unwrap();
    let hour = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 3600;
    disk.put(&format!("unscripted-tmp/{}/old.txt", hour - 25), "old").await.unwrap();
    disk.put(&format!("unscripted-tmp/{}/recent.txt", hour - 2), "recent").await.unwrap();
    app.post("/unscripted/upload").attach("files[]", Attachment::from_data(b"hello".to_vec(), "hi.txt")).await.assert_ok();
    disk.assert_missing(&format!("unscripted-tmp/{}/old.txt", hour - 25)).await;
    disk.assert_exists(&format!("unscripted-tmp/{}/recent.txt", hour - 2)).await;
}

#[laravel::test(app = create)]
async fn the_helper_runs_actions_and_server_functions(_app: Application) {
    let mut todos = unscripted_ui::testing::test::<Todos>(json!({ "title": "Groceries" })).await;
    todos.assert_see("Groceries (1)").assert_set("items", ["from mount"]);

    todos.call("add", json!([])).await;
    todos.assert_has_errors("draft").assert_see("Say what to add.");

    todos.set("draft", "  Milk").await;
    todos.assert_set("draft", "Milk");
    todos.call("add", json!([])).await;
    todos.assert_has_no_errors().assert_see("<p>Milk</p>").assert_set("draft", "").assert_dispatched_with("added", 2);

    todos.call("leave", json!([])).await;
    todos.assert_redirect("/bye");
}

#[laravel::test(app = create)]
async fn typing_in_one_field_keeps_the_others_errors(_app: Application) {
    let mut signup = unscripted_ui::testing::test::<Signup>(json!({})).await;
    signup.call("submit", json!([])).await;
    signup.assert_has_errors("form.username").assert_has_errors("form.email").assert_see("Too short.").assert_see("Not an email.");

    // `updated` gets the whole path, and succeeds: only the field that changed loses its error.
    signup.set("form.username", "annie").await;
    signup.assert_set("seen", ["form.username"]).assert_dont_see("Too short.").assert_see("Not an email.");
    signup.assert_has_errors("form.email");

    // Setting a parent clears the errors under it.
    signup.set("form", json!({ "username": "annie", "email": "x" })).await;
    signup.assert_set("seen", ["form.username", "form"]).assert_dont_see("Not an email.");

    // An action that fails with field errors replaces them; one that succeeds clears them.
    signup.call("submit", json!([])).await;
    signup.assert_see("Not an email.").assert_dont_see("Too short.");
    signup.set("form.email", "a@b.c").await.call("submit", json!([])).await;
    signup.assert_has_no_errors();
}

#[laravel::test(app = create)]
async fn templates_have_includes_loop_controls_and_tojson(_app: Application) {
    let mut signup = unscripted_ui::testing::test::<Signup>(json!({})).await;
    for path in ["a", "b", "c"] {
        signup.set(path, "").await;
    }
    signup.assert_see(r#"["a","b","c"]"#).assert_see("<i>a</i><i>b</i><span>");
    signup.assert_dont_see("<i>c</i>");
}

#[laravel::test(app = create)]
async fn a_field_named_errors_fails_to_render_clearly(_app: Application) {
    let Err(error) = unscripted_ui::render(&Clash::default()) else { panic!("it rendered") };
    let error = error.to_string();
    assert!(error.contains("clash has a field called `errors`"), "{error}");
}

#[laravel::test(app = create)]
async fn a_server_functions_dispatches_and_redirect_come_with_its_answer(app: Application) {
    app.post("/unscripted/call").json(body(json!({ "id": 5, "call": "features::finish_signup", "args": [] }))).await.assert_json(json!({
        "id": 5,
        "ok": 7,
        "effects": {
            "dispatches": [{ "name": "signed-up", "payload": { "id": 7 } }, { "name": "hello", "payload": null, "to": "tag" }],
            "navigate": "/welcome",
        },
    }));
    // A call that asks for nothing has no effects, and the next call starts afresh.
    let answer = app.post("/unscripted/call").json(body(json!({ "id": 6, "call": "features::add_item", "args": [[], "Tea"] }))).await.json();
    assert!(answer.get("effects").is_none(), "{answer}");
    // Outside a call there's no page: nothing is kept.
    unscripted_ui::dispatch("nowhere", ());
    unscripted_ui::redirect("/nowhere");
}

#[laravel::test(app = create)]
async fn the_helper_records_what_server_functions_ask_for(_app: Application) {
    let mut signup = unscripted_ui::testing::test::<Signup>(json!({})).await;
    signup.call("finish", json!([])).await;
    signup.assert_dispatched_with("signed-up", json!({ "id": 7 })).assert_dispatched("hello").assert_redirect("/welcome");
    signup.call("submit", json!([])).await;
    signup.assert_not_dispatched("signed-up");
}
