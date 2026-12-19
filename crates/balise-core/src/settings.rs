//! The app's own settings: `#[derive(Settings)]` on a struct declares a section of
//! `balise.toml`, and the struct is read as a parameter of a handler, a guard, a task or a
//! startup function.
//!
//! Each field is a regular [`Setting`], registered with the settings of the modules: it is read,
//! checked and listed like Balise's own (`balise.toml`, `[env.<name>]`, `BALISE_<SECTION>_<FIELD>`,
//! `config check`). The values are kept with the shared states, so that a test has its own.

use std::any::TypeId;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use crate::config::load::{Raw, variable_name};
use crate::config::{Config, Environment, Kind, Requirement, Setting};
use crate::error::Error;
use crate::error_codes::{CFG0002, CFG0013, CFG0014, CFG0015, CFG0016, CFG0017, CFG0018};
use crate::event::{Event, Level};
use crate::state::{StateValue, Store};

/// A setting that must stay secret: a token, a password. It is given by a variable or a file,
/// never written in `balise.toml`, and neither `Debug` nor logs show it.
///
/// ```ignore
/// #[derive(Settings)]
/// #[settings(section = "cron")]
/// pub struct Cron {
///     pub token: Secret,
/// }
/// // headers.bearer_is(cron.token.expose())
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// The value, for the one place that needs it: a comparison, a header sent.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(crate::log::REDACTED)
    }
}

/// What a field of a settings struct can be. Never implemented by an app.
#[doc(hidden)]
pub trait SettingValue: Sized {
    /// What a valid value looks like, as messages say it.
    const EXPECTED: &'static str;
    const SECRET: bool = false;
    fn parse(text: &str) -> Option<Self>;
}

impl SettingValue for String {
    const EXPECTED: &'static str = "a non-empty text";
    fn parse(text: &str) -> Option<String> {
        (!text.trim().is_empty()).then(|| text.to_string())
    }
}

impl SettingValue for Secret {
    const EXPECTED: &'static str = "a non-empty text";
    const SECRET: bool = true;
    fn parse(text: &str) -> Option<Secret> {
        (!text.is_empty()).then(|| Secret(text.to_string()))
    }
}

impl SettingValue for bool {
    const EXPECTED: &'static str = "`true` or `false`";
    fn parse(text: &str) -> Option<bool> {
        match text {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

impl SettingValue for f64 {
    const EXPECTED: &'static str = "a number, such as `0.5`";
    fn parse(text: &str) -> Option<f64> {
        text.trim().parse().ok().filter(|n: &f64| n.is_finite())
    }
}

impl SettingValue for Duration {
    const EXPECTED: &'static str = "a duration such as `30s`, `2m` or `500ms`";
    fn parse(text: &str) -> Option<Duration> {
        crate::text::parse_duration(text)
    }
}

macro_rules! whole_numbers {
    ($($type:ty),*) => {
        $(impl SettingValue for $type {
            const EXPECTED: &'static str = concat!("a whole number, from ", stringify!($type));
            fn parse(text: &str) -> Option<$type> {
                text.trim().parse().ok()
            }
        })*
    };
}

whole_numbers!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

/// One field of a settings struct, as its derive declares it.
#[derive(Debug)]
pub struct AppField {
    /// `cron.token`.
    pub key: &'static str,
    /// Its doc comment.
    pub doc: &'static str,
    /// No default, and not an `Option`: the app does not run without it.
    pub required: bool,
    pub secret: bool,
    /// The default, as `balise.toml` writes it.
    pub default: Option<&'static str>,
}

/// The first required field with no value.
#[derive(Debug)]
pub struct Missing {
    pub key: &'static str,
}

/// One `#[derive(Settings)]` struct.
pub struct AppSettings {
    /// `Cron`.
    pub name: &'static str,
    pub section: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub type_id: fn() -> TypeId,
    pub fields: &'static [AppField],
    /// The struct, from a configuration.
    pub build: fn(&Config) -> Result<StateValue, Missing>,
}

#[doc(hidden)]
#[linkme::distributed_slice]
pub static APP_SETTINGS: [AppSettings];

/// Registers a settings struct. Used by `#[derive(Settings)]`, never written by hand.
#[doc(hidden)]
#[macro_export]
macro_rules! __register_app_settings {
    ($name:ident, $settings:expr) => {
        #[$crate::registry::__linkme::distributed_slice($crate::settings::APP_SETTINGS)]
        #[linkme(crate = $crate::registry::__linkme)]
        static $name: $crate::settings::AppSettings = $settings;
    };
}

/// The settings structs of the app.
pub fn app_settings() -> &'static [AppSettings] {
    &APP_SETTINGS
}

/// The variables that give the app's own settings, sorted: `BALISE_<SECTION>_<FIELD>`, and
/// `<NAME>_FILE` too for a secret. A deploy, or `balise dev`, passes these to the app.
pub fn variables() -> Vec<String> {
    let mut names = Vec::new();
    for field in app_settings().iter().flat_map(|settings| settings.fields) {
        let name = variable_name(field.key);
        if field.secret {
            names.push(format!("{name}_FILE"));
        }
        names.push(name);
    }
    names.sort();
    names.dedup();
    names
}

/// A value as `balise.toml` or a variable writes it.
fn text_of(raw: &Raw) -> Option<String> {
    match raw {
        Raw::Text(text) => Some(text.clone()),
        Raw::Integer(n) => Some(n.to_string()),
        Raw::Float(n) => Some(n.to_string()),
        Raw::Bool(b) => Some(b.to_string()),
        Raw::Other(_) => None,
    }
}

/// `Setting::apply` of a field: the value is valid for its type, then kept.
#[doc(hidden)]
pub fn apply<T: SettingValue>(config: &mut Config, raw: &Raw, key: &'static str) -> bool {
    match text_of(raw) {
        Some(text) if T::parse(&text).is_some() => {
            config.set_module(key, text);
            true
        }
        _ => false,
    }
}

/// `Setting::value` of a field: what the configuration gives, or the default.
#[doc(hidden)]
pub fn value(
    config: &Config,
    key: &'static str,
    default: Option<&'static str>,
    secret: bool,
) -> Option<String> {
    let value = config.module(key).or(default)?;
    Some(match secret {
        true => crate::log::REDACTED.to_string(),
        false => value.to_string(),
    })
}

/// A required field, or one with a default.
#[doc(hidden)]
pub fn field<T: SettingValue>(
    config: &Config,
    key: &'static str,
    default: Option<&'static str>,
) -> Result<T, Missing> {
    config
        .module(key)
        .or(default)
        .and_then(T::parse)
        .ok_or(Missing { key })
}

/// An optional field.
#[doc(hidden)]
pub fn optional<T: SettingValue>(config: &Config, key: &'static str) -> Option<T> {
    config.module(key).and_then(T::parse)
}

/// What a struct whose secret is not set gives: the error of a read in dev and test.
struct Unavailable {
    key: &'static str,
}

/// The values of every settings struct, for a configuration.
pub fn values(config: &Config) -> Vec<(TypeId, StateValue)> {
    app_settings()
        .iter()
        .map(|settings| {
            let value: StateValue = match (settings.build)(config) {
                Ok(value) => value,
                Err(missing) => Arc::new(Unavailable { key: missing.key }),
            };
            ((settings.type_id)(), value)
        })
        .collect()
}

/// `store` with the settings of `config`: a test changes one, and rebuilds them.
pub fn installed(store: &Store, config: &Config) -> Store {
    let mut map = (**store).clone();
    map.extend(values(config));
    Arc::new(map)
}

/// The settings struct a handler, a guard or a task reads.
#[doc(hidden)]
pub fn get<T: Clone + Send + Sync + 'static>() -> impl Future<Output = Result<T, Error>> + Send {
    let found = crate::state::current().and_then(|store| store.get(&TypeId::of::<T>()).cloned());
    let result = match found {
        Some(value) => match value.downcast::<T>() {
            Ok(value) => Ok((*value).clone()),
            Err(other) => Err(match other.downcast::<Unavailable>() {
                Ok(unavailable) => unavailable_error(unavailable.key),
                Err(_) => outside(),
            }),
        },
        None => Err(outside()),
    };
    async move { result }
}

fn unavailable_error(key: &str) -> Error {
    Error::coded(
        500,
        CFG0016,
        &[("key", key), ("variable", &variable_name(key))],
    )
}

fn outside() -> Error {
    Error::coded(500, CFG0018, &[])
}

fn secret_key(key: &str) -> bool {
    app_settings()
        .iter()
        .flat_map(|settings| settings.fields)
        .any(|field| field.key == key && field.secret)
}

/// What the app needs of its settings, as `config check` and the startup ask: a required
/// field with no value. A secret is given by the deploy: it is only needed in production.
pub fn requirements(config: &Config) -> Vec<Requirement> {
    let mut needs = Vec::new();
    for settings in app_settings() {
        for field in settings.fields.iter().filter(|f| f.required) {
            if config.module(field.key).is_some() {
                continue;
            }
            let variable = variable_name(field.key);
            let args = [("key", field.key), ("variable", variable.as_str())];
            match field.secret {
                true if config.environment == Environment::Prod => needs.push(Requirement {
                    name: variable_leaked(&variable),
                    secret: true,
                    event: located(Event::coded(Level::Error, CFG0015, &args), settings),
                }),
                true => {}
                false => needs.push(Requirement {
                    name: field.key,
                    secret: false,
                    event: located(Event::coded(Level::Error, CFG0014, &args), settings),
                }),
            }
        }
    }
    needs
}

/// The text of a variable name, for the life of the process: it is only built to be reported.
fn variable_leaked(variable: &str) -> &'static str {
    Box::leak(variable.to_string().into_boxed_str())
}

fn located(mut event: Event, settings: &AppSettings) -> Event {
    event.location = Some(format!("{}:{}", settings.file, settings.line));
    event
}

crate::__register_config_check!(APP_SETTINGS_CHECK, requirements);

/// Where a setting of the app is declared: `src/cron/mod.rs:12`.
pub fn declared_at(key: &str) -> Option<String> {
    app_settings()
        .iter()
        .find(|settings| settings.fields.iter().any(|field| field.key == key))
        .map(|settings| format!("{}:{}", settings.file, settings.line))
}

/// A section or a key declared twice, or one of Balise's: checked once at startup.
#[allow(clippy::result_large_err)] // startup only: the size costs nothing
pub fn check() -> Result<(), Event> {
    let all = crate::config::settings();
    for settings in app_settings() {
        for field in settings.fields {
            let declared = all.iter().filter(|s| s.key == field.key).count();
            let valid = settings
                .section
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                && !settings.section.is_empty();
            let reason = match (valid, declared) {
                (false, _) => Some(format!(
                    "the section `{}` is written in lowercase letters, digits and `_`",
                    settings.section
                )),
                (_, 1) => None,
                _ => Some(format!(
                    "`{}` is already a setting of Balise, of a module or of another struct",
                    field.key
                )),
            };
            if let Some(reason) = reason {
                let mut event = Event::coded(
                    Level::Error,
                    CFG0013,
                    &[("name", settings.name), ("reason", &reason)],
                );
                event.location = Some(format!("{}:{}", settings.file, settings.line));
                return Err(event);
            }
        }
    }
    Ok(())
}

/// Changes a setting of the app in a test's configuration, validated as a file or a variable
/// would be. The error says what was wrong.
#[allow(clippy::result_large_err)] // tests only
pub fn set(config: &mut Config, key: &str, value: &str) -> Result<(), Event> {
    let setting: Option<&Setting> = crate::config::settings()
        .into_iter()
        .find(|setting| setting.key == key && declared_at(key).is_some());
    let Some(setting) = setting else {
        let keys: Vec<&str> = app_settings()
            .iter()
            .flat_map(|settings| settings.fields.iter().map(|field| field.key))
            .collect();
        return Err(crate::config::load::coded_with_suggestion(
            CFG0017,
            &[("key", key)],
            key,
            &keys,
        ));
    };
    if (setting.apply)(config, &Raw::Text(value.to_string())) {
        return Ok(());
    }
    let shown = match secret_key(key) {
        true => format!("`{}`", crate::log::REDACTED),
        false => format!("`{value}`"),
    };
    Err(Event::coded(
        Level::Error,
        CFG0002,
        &[
            ("key", key),
            ("value", &shown),
            ("source", "`TestApp::setting`"),
            ("expected", setting.expected),
        ],
    ))
}

/// The kind a field has: a secret, or a setting a wrong value of which stops the startup.
#[doc(hidden)]
pub const fn kind(secret: bool) -> Kind {
    match secret {
        true => Kind::Secret,
        false => Kind::Critical,
    }
}
