use laravel::http::Request;
use laravel::http::client::Attachment;
use laravel::storage;
use laravel::testing::prelude::*;
use laravel::view::view;
use serde::{Deserialize, Serialize};
use unscripted_ui::testing::test;
use unscripted_ui::{Component, Ui, Upload, actions};

const FRUIT: [&str; 4] = ["apple", "banana", "grape", "apricot"];

#[derive(Serialize, Deserialize, Default, Component)]
#[serde(rename_all = "camelCase")]
#[component(view = "components.search", layout = "layout")]
pub struct Search {
    #[url]
    pub q: String,
    #[url]
    pub page: u32,
    pub per_page: u32,
    #[serde(rename = "mounted_by")]
    mounted_by: String,
    results: Vec<String>,
    #[serde(skip)]
    #[allow(dead_code)]
    pub cache: Option<String>,
}

#[actions]
impl Search {
    pub async fn mount(&mut self, request: &Request) {
        self.mounted_by = request.method().to_string();
        self.results = FRUIT.iter().filter(|fruit| fruit.contains(&self.q)).map(|fruit| (*fruit).to_owned()).collect();
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.team")]
pub struct Team {
    members: Vec<String>,
}

#[actions]
impl Team {
    pub async fn rename(&mut self, index: usize, name: String) {
        self.members[index] = name;
    }

    pub async fn mount(&mut self) {}
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.profile")]
pub struct Profile {
    #[reactive]
    pub name: String,
    pub nickname: String,
}

#[actions]
impl Profile {}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.slow")]
pub struct Slow {
    n: u32,
    loaded: bool,
}

#[actions]
impl Slow {
    pub async fn mount(&mut self) -> laravel::Result<()> {
        self.loaded = true;
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.chat")]
pub struct Chat {
    answer: String,
}

#[actions]
impl Chat {
    #[stream]
    pub async fn ask(&mut self) {
        for word in ["Hel", "lo"] {
            unscripted_ui::stream("answer", word);
            self.answer.push_str(word);
        }
    }
}

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.avatar")]
pub struct Avatar {
    pub photo: Option<Upload>,
    saved: String,
}

#[actions]
impl Avatar {
    pub async fn save(&mut self) -> laravel::Result<()> {
        if let Some(photo) = self.photo.take() {
            assert_eq!(photo.content_type(), Some("image/png"));
            self.saved = photo.store("avatars").await?;
        }
        Ok(())
    }
}

fn create() -> Application {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app"))
        .with_providers(|providers| {
            providers.add(
                Ui::new()
                    .component::<Search>()
                    .component::<Team>()
                    .component::<Profile>()
                    .component::<Slow>()
                    .component::<Chat>()
                    .component::<Avatar>(),
            );
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.get("/search", unscripted_ui::page::<Search>);
                route.get("/lazy", async || view("lazy_page", ()));
                route.get("/eager", async || view("eager_page", ()));
                route.get("/team", async || view("team_page", ()));
            });
        })
        .create()
}

fn attr(html: &str, component: &str, name: &str) -> String {
    let start = html.find(&format!(r#"u-component="{component}""#)).unwrap_or(0);
    let rest = &html[start..];
    let from = rest.find(&format!(r#" {name}=""#)).expect(name) + name.len() + 3;
    rest[from..from + rest[from..].find('"').unwrap()].replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&")
}

fn body(update: serde_json::Value) -> serde_json::Value {
    json!({ "update": update.to_string() })
}

#[laravel::test(app = create)]
async fn a_page_component_mounts_from_the_query_string_in_its_layout(app: Application) {
    let html = app.get("/search?q=ap&page=2").await.assert_ok().text();
    assert!(html.contains("<main><div u-component=\"components.search\""), "{html}");
    assert!(html.contains("<li>apple</li><li>grape</li><li>apricot</li>"), "{html}");
    assert!(!html.contains("banana"));
    assert!(html.contains("page 2 of"), "{html}");
    assert!(html.contains("mounted by GET"), "{html}");
    assert!(html.contains(r#"u-url="[&quot;q&quot;,&quot;page&quot;]""#), "{html}");
}

#[laravel::test(app = create)]
async fn a_query_value_that_doesnt_fit_keeps_the_default(app: Application) {
    app.get("/search?page=abc").await.assert_ok().assert_see("page 0 of");
}

#[laravel::test(app = create)]
async fn model_names_follow_serde(app: Application) {
    let mut search = test::<Search>(&app, json!({ "q": "gr" })).await;
    search.assert_see("<li>grape</li>").assert_see("mounted by POST");

    search.set("perPage", 5).refresh().await;
    search.assert_set("perPage", 5).assert_see("of 5 per page");

    assert_eq!(search.call_status("$refresh", json!([])).await, 200);
    search.set("per_page", 9);
    assert_eq!(search.call_status("$refresh", json!([])).await, 403, "the Rust name isn't the field's name");
    search.set("mounted_by", "x");
    assert_eq!(search.call_status("$refresh", json!([])).await, 403, "private fields stay private when renamed");
}

#[laravel::test(app = create)]
async fn a_lazy_child_loads_after_the_page(app: Application) {
    let html = app.get("/lazy").await.assert_ok().text();
    assert!(html.contains("Loading…") && !html.contains("Slow 2"), "{html}");

    let start = html.find("u-lazy=\"").unwrap() + 8;
    let token = &html[start..start + html[start..].find('"').unwrap()];
    let id = attr(&html, "", "u-id");
    let reply = app.post("/unscripted/mount").json(body(json!({ "token": token }))).await;
    reply.assert_ok();
    let loaded = reply.json()["html"].as_str().unwrap().to_owned();
    assert!(loaded.contains("Slow 2, loaded: true"), "the mount hook ran: {loaded}");
    assert!(loaded.contains(&format!(r#"u-id="{id}""#)), "it keeps the id its parent knows: {loaded}");
}

#[laravel::test(app = create)]
async fn a_template_cant_mount_a_child_with_a_mount_hook_eagerly(app: Application) {
    let response = app.get("/eager").await;
    response.assert_server_error();
}

#[laravel::test(app = create)]
async fn a_kept_child_gets_new_reactive_props_and_keeps_the_rest(app: Application) {
    let mut team = test::<Team>(&app, json!({ "members": ["Ann", "Bo"] })).await;
    team.assert_see("<p").assert_see("Ann (Ann!)");
    let ann = team.html().to_owned();
    let ann_snapshot = attr(&ann, "components.profile", "u-snapshot");
    let first_hash = attr(&ann, "components.profile", "u-props-hash");

    team.call("rename", json!([0, "Annie"])).await;
    let html = team.html().to_owned();
    assert!(html.contains("u-placeholder"), "{html}");
    let placeholder = &html[html.find("u-placeholder").unwrap()..];
    let new_hash = attr(placeholder, "", "u-props-hash");
    assert_ne!(first_hash, new_hash, "the hash changes with the props");
    let props = attr(placeholder, "", "u-props");

    // The page passes the new props on to the child it has.
    let reply = app
        .post("/unscripted/update")
        .json(body(json!({ "snapshot": ann_snapshot, "updates": { "nickname": "Queen" }, "props": props })))
        .await;
    reply.assert_ok();
    let child = reply.json()["html"].as_str().unwrap().to_owned();
    assert!(child.contains("Annie (Queen)"), "name is reactive; nickname keeps the child's own value: {child}");
}

#[laravel::test(app = create)]
async fn a_stream_action_sends_its_text_before_the_render(app: Application) {
    let chat = test::<Chat>(&app, json!({})).await;
    let snapshot = attr(chat.html(), "components.chat", "u-snapshot");
    let response = app.post("/unscripted/update").json(body(json!({ "snapshot": snapshot, "calls": [{ "method": "ask" }] }))).await;
    response.assert_ok().assert_header("content-type", "application/x-ndjson");
    let lines: Vec<serde_json::Value> = response.text().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines[0], json!({ "stream": { "to": "answer", "content": "Hel", "replace": false } }));
    assert_eq!(lines[1]["stream"]["content"], "lo");
    assert!(lines[2]["html"].as_str().unwrap().contains(">Hello</p>"), "{:?}", lines[2]);
}

#[laravel::test(app = create)]
async fn an_upload_waits_until_an_action_stores_it(app: Application) {
    let disk = storage::fake("local").unwrap();
    let response = app.post("/unscripted/upload").attach("files[]", Attachment::fake_image("me.png", 10, 10)).await;
    response.assert_ok();
    let token = response.json()["tokens"][0].as_str().unwrap().to_owned();

    let mut avatar = test::<Avatar>(&app, json!({})).await;
    avatar.set("photo", &token).call("save", json!([])).await;
    let saved = avatar.state()["saved"].as_str().unwrap().to_owned();
    assert!(saved.starts_with("avatars/"), "{saved}");
    assert!(disk.exists(&saved).await.unwrap());

    avatar.set("photo", "not a token");
    assert_eq!(avatar.call_status("save", json!([])).await, 422, "a made-up token isn't an upload");
}
