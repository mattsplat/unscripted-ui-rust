//! Polling, private topics, mounting, pages, lazy children, uploads, streaming, and the test helper.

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
async fn a_lazy_child_mounts_through_the_server(app: Application) {
    app.post("/unscripted/call")
        .json(body(json!({ "id": 1, "call": "unscripted::mount", "args": ["todos", { "title": "Lazy" }] })))
        .await
        .assert_json(json!({ "ok": { "title": "Lazy", "items": ["from mount"] } }));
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
        .json(body(json!({ "id": 3, "call": "features::upload_size", "args": [file] })))
        .await
        .assert_json(json!({ "ok": 5 }));
    let forged = json!({ "token": "made-up", "name": "x", "size": 1 });
    app.post("/unscripted/call")
        .json(body(json!({ "id": 4, "call": "features::upload_size", "args": [forged] })))
        .await
        .assert_json(json!({ "err": { "status": 422 } }));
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
