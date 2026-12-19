//! `#[derive(Settings)]`: the app's own settings, read from `balise.toml` and variables like
//! Balise's, kept with the states so that each test has its own.

use std::time::Duration;

use balise::prelude::*;
use balise_core::config::load::{self, Files, Mode};
use balise_core::config::{Config, Environment};
use balise_core::error_codes::{CFG0001, CFG0002, CFG0005, CFG0014, CFG0015, CFG0017};
use balise_core::settings;
use balise_core::state;

#[derive(Settings)]
#[settings(section = "cron")]
pub struct Cron {
    /// The bearer token the scheduler sends.
    pub token: Secret,
    /// Where the rendering service is.
    pub render_url: String,
    #[setting(default = "30s")]
    pub render_timeout: Duration,
    #[setting(default = 3)]
    pub retries: u32,
    pub notify: Option<String>,
}

#[derive(Settings)]
#[settings(section = "signup")]
struct SignUp {
    #[setting(default = true)]
    open: bool,
}

const TOML: &str = r#"
[cron]
render_url = "http://renderer:8080"

[env.test.cron]
render_url = "http://renderer.test"

[env.prod.signup]
open = false
"#;

fn files(config: &'static str) -> Files {
    Files {
        migrations: &[],
        assets: &[],
        config,
        budgets: "",
        crate_name: "app",
        version: "0.1.0",
        commit: None,
        root: "/app",
    }
}

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

fn load(
    environment: Environment,
    text: &'static str,
    variables: &[(&str, &str)],
    mode: Mode,
) -> Result<Config, Vec<String>> {
    load::load(
        &files(text),
        environment,
        Environment::Prod,
        &vars(variables),
        mode,
    )
    .map(|loaded| loaded.config)
    .map_err(|events| {
        events
            .iter()
            .map(|e| e.code.map(|c| c.code()).unwrap_or("").to_string())
            .collect()
    })
}

/// Runs `work` as a test of its own, with the settings of `config`.
async fn with<F: std::future::Future>(config: &Config, work: F) -> F::Output {
    let store = state::build(&state::STATES, balise::__private::routes(), config)
        .await
        .unwrap();
    state::with_store(store, work).await
}

async fn read_cron() -> Result<Cron> {
    balise::__private::settings::get::<Cron>().await
}

#[test]
fn the_declaration_is_checked_and_listed_with_the_settings_of_balise() {
    settings::check().unwrap();
    let keys: Vec<&str> = balise_core::config::settings()
        .iter()
        .map(|s| s.key)
        .collect();
    for key in [
        "cron.token",
        "cron.render_url",
        "cron.render_timeout",
        "cron.retries",
        "cron.notify",
        "signup.open",
    ] {
        assert!(keys.contains(&key), "{key}");
    }
    let at = settings::declared_at("cron.token").unwrap();
    assert!(at.starts_with("crates/balise/tests/settings.rs:"), "{at}");
    assert_eq!(settings::declared_at("port"), None);
}

#[test]
fn the_variables_of_the_declared_settings_are_listed_with_the_file_of_a_secret() {
    let variables = settings::variables();
    for name in [
        "BALISE_CRON_TOKEN",
        "BALISE_CRON_TOKEN_FILE",
        "BALISE_CRON_RENDER_URL",
        "BALISE_CRON_NOTIFY",
        "BALISE_SIGNUP_OPEN",
    ] {
        assert!(variables.iter().any(|v| v == name), "{name}");
    }
    assert!(!variables.iter().any(|v| v == "BALISE_CRON_RENDER_URL_FILE"));
    let mut sorted = variables.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(variables, sorted);
}

#[test]
fn values_come_from_the_file_by_environment_and_from_variables() {
    let dev = load(Environment::Dev, TOML, &[], Mode::Start).unwrap();
    assert_eq!(dev.module("cron.render_url"), Some("http://renderer:8080"));
    let test = load(Environment::Test, TOML, &[], Mode::Start).unwrap();
    assert_eq!(test.module("cron.render_url"), Some("http://renderer.test"));
    let prod = load(Environment::Prod, TOML, &[], Mode::Start).unwrap();
    assert_eq!(prod.module("signup.open"), Some("false"));
    let variable = load(
        Environment::Dev,
        TOML,
        &[("BALISE_CRON_RENDER_URL", "http://elsewhere")],
        Mode::Start,
    )
    .unwrap();
    assert_eq!(variable.module("cron.render_url"), Some("http://elsewhere"));
}

#[test]
fn a_secret_is_given_by_a_variable_and_never_written_in_the_file() {
    let config = load(
        Environment::Dev,
        TOML,
        &[("BALISE_CRON_TOKEN", "s3cret")],
        Mode::Start,
    )
    .unwrap();
    assert_eq!(config.module("cron.token"), Some("s3cret"));
    let written = "[cron]\ntoken = \"s3cret\"\nrender_url = \"x\"\n";
    let errors = load(Environment::Dev, written, &[], Mode::Start).unwrap_err();
    assert!(errors.contains(&CFG0005.code().to_string()), "{errors:?}");
}

#[test]
fn a_wrong_key_or_value_is_reported_with_its_code_in_every_environment() {
    for environment in [Environment::Dev, Environment::Prod] {
        let typo = "[cron]\nrender_ur = \"x\"\n";
        let errors = load(environment, typo, &[], Mode::Start);
        // In production an unknown key only warns; a value that is wrong never does.
        if environment == Environment::Dev {
            assert_eq!(errors.unwrap_err(), vec![CFG0001.code().to_string()]);
        }
        let bad = "[cron]\nrender_timeout = \"soon\"\n[signup]\nopen = \"maybe\"\n";
        let errors = load(environment, bad, &[], Mode::Start).unwrap_err();
        assert_eq!(
            errors,
            vec![CFG0002.code().to_string(); 2],
            "{environment:?}"
        );
    }
}

#[test]
fn a_required_setting_is_an_error_everywhere_and_a_secret_only_in_production() {
    let codes = |config: &Config| -> Vec<(&'static str, bool)> {
        let mut needs: Vec<_> = settings::requirements(config)
            .into_iter()
            .map(|need| (need.event.code.unwrap().code(), need.secret))
            .collect();
        needs.sort();
        needs
    };
    // No render_url anywhere, no token.
    let empty = load(Environment::Dev, "", &[], Mode::Start).unwrap();
    assert_eq!(codes(&empty), vec![(CFG0014.code(), false)]);
    let prod = load(Environment::Prod, "", &[], Mode::Start).unwrap();
    assert_eq!(
        codes(&prod),
        vec![(CFG0014.code(), false), (CFG0015.code(), true)]
    );
    let given = load(
        Environment::Prod,
        TOML,
        &[("BALISE_CRON_TOKEN", "s3cret")],
        Mode::Start,
    )
    .unwrap();
    assert!(codes(&given).is_empty());
}

#[tokio::test]
async fn a_struct_reads_its_values_defaults_and_options() {
    let config = load(
        Environment::Test,
        TOML,
        &[("BALISE_CRON_TOKEN", "s3cret")],
        Mode::Start,
    )
    .unwrap();
    with(&config, async {
        let cron = read_cron().await.unwrap();
        assert_eq!(cron.token.expose(), "s3cret");
        assert_eq!(cron.render_url, "http://renderer.test");
        assert_eq!(cron.render_timeout, Duration::from_secs(30));
        assert_eq!(cron.retries, 3);
        assert_eq!(cron.notify, None);
        // Debug never shows a secret.
        assert!(!format!("{cron:?}").contains("s3cret"));
        assert!(format!("{cron:?}").contains("***"));
    })
    .await;
}

#[tokio::test]
async fn a_secret_not_set_fails_the_read_not_the_start_in_dev_and_test() {
    let config = load(Environment::Test, TOML, &[], Mode::Start).unwrap();
    with(&config, async {
        let error = read_cron().await.unwrap_err();
        assert_eq!(error.code(), "CFG0016");
        assert_eq!(error.status(), 500);
        // Another struct is not concerned.
        let signup = balise::__private::settings::get::<SignUp>().await.unwrap();
        assert!(signup.open);
    })
    .await;
}

#[tokio::test]
async fn reading_outside_the_app_is_a_coded_error() {
    let error = read_cron().await.unwrap_err();
    assert_eq!(error.code(), "CFG0018");
}

#[tokio::test]
async fn two_tests_with_different_settings_never_see_each_other() {
    let mut handles = Vec::new();
    for n in 0..8 {
        handles.push(tokio::spawn(async move {
            let mut config = load(Environment::Test, TOML, &[], Mode::Start).unwrap();
            settings::set(&mut config, "cron.token", &format!("token-{n}")).unwrap();
            settings::set(&mut config, "cron.retries", &n.to_string()).unwrap();
            with(&config, async {
                for _ in 0..5 {
                    tokio::task::yield_now().await;
                    let cron = read_cron().await.unwrap();
                    assert_eq!(cron.token.expose(), format!("token-{n}"));
                    assert_eq!(cron.retries, n);
                }
            })
            .await;
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
}

#[test]
fn a_test_sets_a_setting_as_a_file_would_and_a_wrong_one_fails() {
    let mut config = Config::defaults(Environment::Test);
    settings::set(&mut config, "signup.open", "false").unwrap();
    assert_eq!(config.module("signup.open"), Some("false"));
    let event = settings::set(&mut config, "signup.open", "maybe").unwrap_err();
    assert_eq!(event.code, Some(CFG0002));
    assert!(
        event.message.contains("TestApp::setting"),
        "{}",
        event.message
    );
    let secret = settings::set(&mut config, "cron.token", "").unwrap_err();
    assert_eq!(secret.code, Some(CFG0002));
    let event = settings::set(&mut config, "signup.opne", "false").unwrap_err();
    assert_eq!(event.code, Some(CFG0017));
    assert!(event.message.contains("signup.open"), "{}", event.message);
    // Balise's own keys are not changed by a test.
    let own = settings::set(&mut config, "log.level", "debug").unwrap_err();
    assert_eq!(own.code, Some(CFG0017));
}
