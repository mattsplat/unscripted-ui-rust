use laravel::testing::prelude::*;
use laravel::view::view;
use serde::{Deserialize, Serialize};
use unscripted_ui::{Component, Ui, actions};

#[derive(Serialize, Deserialize, Component)]
#[component(view = "components.list")]
pub struct List {
    pub title: String,
    items: Vec<String>,
    renames: u32,
}

impl Default for List {
    fn default() -> Self {
        Self { title: String::new(), items: vec!["Milk".into(), "Eggs".into()], renames: 0 }
    }
}

#[actions]
impl List {
    pub async fn add(&mut self, name: String) {
        self.items.push(name);
    }

    pub async fn save(&mut self) {
        unscripted_ui::redirect("/saved");
    }

    #[on("renamed")]
    pub async fn count(&mut self, _payload: serde_json::Value) {
        self.renames += 1;
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.item")]
pub struct Item {
    pub name: String,
}

#[actions]
impl Item {
    pub async fn rename(&mut self, name: String) {
        unscripted_ui::dispatch("renamed", serde_json::json!({ "from": self.name, "to": name }));
        unscripted_ui::dispatch_to::<List>("only-lists", ());
        self.name = name;
    }
}

fn create() -> Application {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app"))
        .with_providers(|providers| {
            providers.add(Ui::new().component::<List>().component::<Item>());
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/", async || view("list_page", ()));
            });
        })
        .create()
}

fn unescape(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

/// An attribute of the `nth` element whose `u-component` is `component`.
fn attr(html: &str, component: &str, nth: usize, name: &str) -> String {
    let marker = format!(r#"u-component="{component}""#);
    let start = html.match_indices(&marker).nth(nth).expect("no such component").0;
    let rest = &html[start..];
    let from = rest.find(&format!(r#" {name}=""#)).unwrap() + name.len() + 3;
    unescape(&rest[from..from + rest[from..].find('"').unwrap()])
}

fn update(update: serde_json::Value) -> serde_json::Value {
    json!({ "update": update.to_string() })
}

async fn post(app: &Application, body: serde_json::Value) -> serde_json::Value {
    let response = app.post("/unscripted/update").json(update(body)).await;
    response.assert_ok();
    response.json()
}

#[laravel::test(app = create)]
async fn a_template_mounts_components_with_props(app: Application) {
    let html = app.get("/").await.assert_ok().text();
    assert!(html.contains("<h2>Groceries (0 renames)</h2>"), "{html}");
    assert!(html.contains("Item: Milk") && html.contains("Item: Eggs"), "{html}");
    assert_eq!(html.matches(r#"u-component="components.item""#).count(), 2);
}

#[laravel::test(app = create)]
async fn a_parent_renders_placeholders_for_the_children_it_has(app: Application) {
    let page = app.get("/").await.text();
    let milk = attr(&page, "components.item", 0, "u-id");

    let html = post(&app, json!({ "snapshot": attr(&page, "components.list", 0, "u-snapshot"), "calls": [{ "method": "add", "args": ["Jam"] }] })).await["html"]
        .as_str()
        .unwrap()
        .to_owned();

    assert!(html.contains(&format!(r#"<p u-id="{milk}" u-placeholder></p>"#)), "{html}");
    assert!(!html.contains("Item: Milk"), "a kept child isn't rendered again: {html}");
    assert!(html.contains("Item: Jam"), "a new child is mounted: {html}");

    // The next render keeps Jam too.
    let again = post(&app, json!({ "snapshot": attr(&html, "components.list", 0, "u-snapshot") })).await["html"].as_str().unwrap().to_owned();
    assert_eq!(again.matches("u-placeholder").count(), 3, "{again}");
}

#[laravel::test(app = create)]
async fn a_child_updates_on_its_own_and_dispatches_events(app: Application) {
    let page = app.get("/").await.text();
    let reply = post(&app, json!({ "snapshot": attr(&page, "components.item", 0, "u-snapshot"), "calls": [{ "method": "rename", "args": ["Oat milk"] }] })).await;

    let html = reply["html"].as_str().unwrap();
    assert!(html.starts_with("<p u-component=\"components.item\""), "{html}");
    assert!(html.contains("Item: Oat milk"));
    assert_eq!(reply["dispatches"], json!([
        { "name": "renamed", "payload": { "from": "Milk", "to": "Oat milk" } },
        { "name": "only-lists", "payload": null, "to": "components.list" },
    ]));
}

#[laravel::test(app = create)]
async fn listeners_for_events_are_on_the_root(app: Application) {
    let page = app.get("/").await.text();
    let listen: serde_json::Value = serde_json::from_str(&attr(&page, "components.list", 0, "u-listen")).unwrap();
    assert_eq!(listen, json!([{ "kind": "event", "channel": "", "event": "renamed", "method": "count" }]));
}

#[laravel::test(app = create)]
async fn an_action_can_redirect(app: Application) {
    let page = app.get("/").await.text();
    let reply = post(&app, json!({ "snapshot": attr(&page, "components.list", 0, "u-snapshot"), "calls": [{ "method": "save" }] })).await;
    assert_eq!(reply["redirect"], "/saved");
}

#[laravel::test(app = create)]
async fn an_update_with_no_effects_has_none(app: Application) {
    let page = app.get("/").await.text();
    let reply = post(&app, json!({ "snapshot": attr(&page, "components.list", 0, "u-snapshot") })).await;
    assert!(reply.get("redirect").is_none() && reply.get("dispatches").is_none(), "{reply}");
}
