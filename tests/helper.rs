//! `unscripted_ui::testing` itself, and the `updated` hook.

use laravel::testing::prelude::*;
use laravel::validation::invalid;
use serde::{Deserialize, Serialize};
use unscripted_ui::testing::test;
use unscripted_ui::{Component, Ui, actions};

#[derive(Serialize, Deserialize, Default, Component)]
#[component(view = "components.signup")]
pub struct Signup {
    pub email: String,
    checks: u32,
}

#[actions]
impl Signup {
    async fn updated(&mut self, field: &str) -> laravel::Result<()> {
        if field == "email" {
            self.checks += 1;
            if !self.email.contains('@') {
                invalid!(email => "That isn't an email address.");
            }
        }
        Ok(())
    }

    pub async fn submit(&mut self) {
        unscripted_ui::dispatch("signed-up", &self.email);
        unscripted_ui::redirect("/welcome");
    }
}

fn create() -> Application {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app"))
        .with_providers(|providers| {
            providers.add(Ui::new().component::<Signup>());
        })
        .create()
}

#[laravel::test(app = create)]
async fn the_updated_hook_runs_after_a_model_change(app: Application) {
    let mut signup = test::<Signup>(&app, json!({})).await;

    signup.set("email", "nope").refresh().await;
    signup.assert_has_errors("email").assert_see("That isn't an email address.").assert_set("checks", 1);

    signup.set("email", "ann@example.com").refresh().await;
    signup.assert_has_no_errors().assert_set("checks", 2);

    signup.refresh().await;
    signup.assert_set("checks", 2);
}

#[laravel::test(app = create)]
async fn the_helper_sees_dispatches_and_redirects(app: Application) {
    let mut signup = test::<Signup>(&app, json!({ "email": "ann@example.com" })).await;
    signup.call("submit", json!([])).await;
    signup
        .assert_dispatched("signed-up")
        .assert_dispatched_with("signed-up", "ann@example.com")
        .assert_not_dispatched("other")
        .assert_redirect("/welcome");
    assert_eq!(signup.call_status("nothing", json!([])).await, 404);
}
