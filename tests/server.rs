//! The server's side: #[server] functions over POST, the first render, and the socket's guard.

use laravel::testing::prelude::*;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, ServerError, actions, server};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(template = "tests/templates/greeter.html")]
pub struct Greeter {
    pub name: String,
}

#[actions]
impl Greeter {
    pub fn shout(&mut self) {
        self.name = self.name.to_uppercase();
    }
}

#[server]
pub async fn greet(name: String, times: u32) -> Result<String, ServerError> {
    if name.is_empty() {
        return Err(ServerError::invalid("name", "Who should I greet?"));
    }
    Ok(format!("Hello, {name}!").repeat(times as usize))
}

#[server]
pub async fn user_agent() -> Result<Option<String>, ServerError> {
    Ok(unscripted_ui::request().header("user-agent").map(str::to_owned))
}

#[server]
pub async fn fails() -> Result<(), ServerError> {
    Err(laravel::abort_with(403, "Not you.").into())
}

fn create() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new());
        })
        .create()
}

/// What ui.js posts when the page has no socket.
fn call(name: &str, args: serde_json::Value) -> serde_json::Value {
    json!({ "update": json!({ "id": 7, "call": format!("server::{name}"), "args": args }).to_string() })
}

#[laravel::test(app = create)]
async fn a_server_function_answers_a_post(app: Application) {
    app.post("/unscripted/call").json(call("greet", json!(["Ann", 2]))).await.assert_ok().assert_json(json!({
        "id": 7,
        "ok": "Hello, Ann!Hello, Ann!",
    }));
}

#[laravel::test(app = create)]
async fn validation_errors_come_back_by_field(app: Application) {
    app.post("/unscripted/call").json(call("greet", json!(["", 1]))).await.assert_ok().assert_json(json!({
        "id": 7,
        "err": { "status": 422, "message": "Who should I greet?", "errors": { "name": ["Who should I greet?"] } },
    }));
}

#[laravel::test(app = create)]
async fn laravel_errors_keep_their_status(app: Application) {
    app.post("/unscripted/call").json(call("fails", json!([]))).await.assert_json(json!({
        "err": { "status": 403, "message": "Not you." },
    }));
}

#[laravel::test(app = create)]
async fn bad_arguments_and_unknown_functions_fail_cleanly(app: Application) {
    app.post("/unscripted/call").json(call("greet", json!(["Ann", "lots"]))).await.assert_json(json!({ "err": { "status": 422 } }));
    app.post("/unscripted/call").json(call("nothing", json!([]))).await.assert_json(json!({ "err": { "status": 404 } }));
}

#[laravel::test(app = create)]
async fn a_server_function_sees_the_request(app: Application) {
    app.post("/unscripted/call")
        .header("user-agent", "tests/1.0")
        .json(call("user_agent", json!([])))
        .await
        .assert_json(json!({ "ok": "tests/1.0" }));
}

#[laravel::test(app = create)]
async fn the_first_render_carries_the_state(_app: Application) {
    let html = unscripted_ui::render(&Greeter { name: "Ann & Bo".into() }).unwrap().into_string();
    assert_eq!(
        html,
        r#"<div u-component="greeter" u-data="{&quot;name&quot;:&quot;Ann &amp; Bo&quot;}"><p>Hello, Ann &amp; Bo!</p></div>"#
    );
}

fn with_socket() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(unscripted_ui::Ui::new().socket());
        })
        .create()
}

#[laravel::test(app = create)]
async fn without_the_socket_there_is_no_socket_route(app: Application) {
    app.get("/unscripted/socket").await.assert_not_found();
}

#[laravel::test(app = with_socket)]
async fn the_socket_refuses_other_sites(app: Application) {
    app.get("/unscripted/socket")
        .header("origin", "https://elsewhere.example")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .await
        .assert_forbidden();
}

#[laravel::test(app = create)]
async fn the_scripts_are_served(app: Application) {
    app.get("/vendor/unscripted/ui.js").await.assert_ok();
    app.get("/vendor/unscripted/runtime/auto.js").await.assert_ok();
    app.get("/vendor/unscripted/runtime/index.js").await.assert_ok();
}

#[laravel::test(app = create)]
async fn templates_escape_what_they_show(_app: Application) {
    let html = unscripted_ui::render(&Greeter { name: "<script>alert(1)</script>".into() }).unwrap().into_string();
    assert!(!html.contains("<script>"), "{html}");
    assert!(html.contains("&lt;script&gt;"), "{html}");
}
