use laravel::http::Request;
use laravel::testing::prelude::*;
use laravel::validation::Validate;
use laravel::view::view;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, Ui, actions};

#[derive(Serialize, Deserialize, Default, Validate, Component)]
#[component(view = "components.todos")]
pub struct Todos {
    #[validate(required, max_length(20))]
    pub draft: String,
    todos: Vec<String>,
    added_by: String,
    list_id: u32,
}

#[actions]
impl Todos {
    pub async fn add(&mut self, request: &Request) -> laravel::Result<()> {
        self.validate().await?;
        self.todos.push(std::mem::take(&mut self.draft));
        self.added_by = request.method().to_string();
        Ok(())
    }

    pub async fn remove(&mut self, index: usize) {
        if index < self.todos.len() {
            self.todos.remove(index);
        }
    }

    /// Called with the payload when `TodoAdded` is broadcast on this list's channel.
    #[on(private = "lists.{list_id}", event = "TodoAdded")]
    pub async fn pushed(&mut self, payload: serde_json::Value) {
        if let Some(title) = payload["title"].as_str() {
            self.todos.push(title.to_owned());
        }
    }

    /// Not `pub`, so not an action.
    #[allow(dead_code)]
    async fn helper(&mut self) {}
}

fn create() -> Application {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app"))
        .with_providers(|providers| {
            providers.add(Ui::new().component::<Todos>());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || -> laravel::Result<laravel::view::View> {
                    let todos = Todos { todos: vec!["Milk".into()], list_id: 7, ..Default::default() };
                    Ok(view("page", ()).with_html("todos", unscripted_ui::render(&todos)?))
                });
            });
        })
        .create()
}

/// The `u-snapshot` attribute of the first component in `html`.
fn snapshot(html: &str) -> String {
    let start = html.find("u-snapshot=\"").expect("no snapshot") + "u-snapshot=\"".len();
    let end = start + html[start..].find('"').unwrap();
    html[start..end].replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// The body `ui.js` sends: the update, JSON-encoded in one field.
fn update(update: serde_json::Value) -> serde_json::Value {
    json!({ "update": update.to_string() })
}

async fn page_snapshot(app: &Application) -> String {
    snapshot(&app.get("/").await.assert_ok().text())
}

#[laravel::test(app = create)]
async fn the_page_renders_the_component_with_its_snapshot(app: Application) {
    app.get("/")
        .await
        .assert_ok()
        .assert_see("Milk")
        .assert_see_html(r#"<div u-component="components.todos" u-id="#)
        .assert_see("u-snapshot=")
        .assert_see("u-data=");
}

#[laravel::test(app = create)]
async fn an_action_runs_with_the_models_changes(app: Application) {
    let snapshot = page_snapshot(&app).await;
    let response = app
        .post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "updates": { "draft": "Eggs" }, "calls": [{ "method": "add" }] })))
        .await;

    response.assert_ok();
    let html = response.json()["html"].as_str().unwrap().to_owned();
    assert!(html.contains("Milk") && html.contains("Eggs"), "{html}");
    assert!(html.contains("Last from POST"), "the action gets the request: {html}");
    assert!(html.contains(r#"&quot;draft&quot;:&quot;&quot;"#), "draft is cleared in u-data: {html}");
}

#[laravel::test(app = create)]
async fn arguments_come_from_the_browser(app: Application) {
    let snapshot = page_snapshot(&app).await;
    let response = app
        .post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "calls": [{ "method": "remove", "args": [0] }] })))
        .await;

    response.assert_ok();
    assert!(!response.json()["html"].as_str().unwrap().contains("Milk"));
}

#[laravel::test(app = create)]
async fn validation_errors_render_in_the_component(app: Application) {
    let snapshot = page_snapshot(&app).await;
    let response = app
        .post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "updates": { "draft": "" }, "calls": [{ "method": "add" }] })))
        .await;

    response.assert_ok();
    let html = response.json()["html"].as_str().unwrap().to_owned();
    assert!(html.contains(r#"<p class="error">"#), "{html}");
    assert!(html.contains("Milk"));
}

#[laravel::test(app = create)]
async fn the_browser_cant_set_private_fields(app: Application) {
    let snapshot = page_snapshot(&app).await;
    app.post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "updates": { "todos": ["Hacked"] } })))
        .await
        .assert_forbidden();
}

#[laravel::test(app = create)]
async fn a_changed_snapshot_is_refused(app: Application) {
    let mut snapshot = page_snapshot(&app).await;
    snapshot.insert(10, 'x');
    app.post("/unscripted/update").json(update(json!({ "snapshot": snapshot }))).await.assert_forbidden();
}

#[laravel::test(app = create)]
async fn only_pub_async_methods_are_actions(app: Application) {
    let snapshot = page_snapshot(&app).await;
    app.post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "calls": [{ "method": "helper" }] })))
        .await
        .assert_not_found();
}

#[laravel::test(app = create)]
async fn bad_arguments_are_a_422(app: Application) {
    let snapshot = page_snapshot(&app).await;
    app.post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "calls": [{ "method": "remove", "args": ["first"] }] })))
        .await
        .assert_unprocessable();
}

#[laravel::test(app = create)]
async fn spaces_and_empty_strings_arrive_as_typed(app: Application) {
    let snapshot = page_snapshot(&app).await;
    let response = app
        .post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "updates": { "draft": "  two words " } })))
        .await;

    response.assert_ok();
    assert!(response.json()["html"].as_str().unwrap().contains("&quot;  two words &quot;"));
}

#[laravel::test(app = create)]
async fn the_script_is_served(app: Application) {
    app.get("/vendor/unscripted/ui.js").await.assert_ok();
}

#[derive(Serialize, Deserialize, Default, Validate)]
pub struct NewTodo {
    #[validate(required)]
    pub title: String,
}

#[laravel::test(app = create)]
async fn a_form_structs_errors_are_named_by_their_path(_app: Application) {
    let error = unscripted_ui::validate(&NewTodo::default(), "form").await.unwrap_err();
    let errors = error.downcast_ref::<laravel::validation::InvalidInput>().unwrap();
    assert!(errors.errors().contains_key("form.title"), "{errors:?}");
}

#[laravel::test(app = create)]
async fn listeners_render_with_their_channels_filled_in(app: Application) {
    app.get("/").await.assert_ok().assert_see_html(
        r#"u-listen="[{&quot;kind&quot;:&quot;private&quot;,&quot;channel&quot;:&quot;lists.7&quot;,&quot;event&quot;:&quot;TodoAdded&quot;,&quot;method&quot;:&quot;pushed&quot;}]""#,
    );
}

#[laravel::test(app = create)]
async fn a_broadcast_calls_its_action_with_the_payload(app: Application) {
    let snapshot = page_snapshot(&app).await;
    let response = app
        .post("/unscripted/update")
        .json(update(json!({ "snapshot": snapshot, "calls": [{ "method": "pushed", "args": [{ "title": "Jam" }] }] })))
        .await;

    response.assert_ok();
    assert!(response.json()["html"].as_str().unwrap().contains("Jam"));
}
