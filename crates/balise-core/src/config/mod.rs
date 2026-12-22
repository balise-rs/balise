//! Configuration, loaded once at startup and passed to whatever needs it.
//!
//! Every default lives here and nowhere else: no other file may hard-code an address, the API
//! prefix or a limit (a test checks it). Values come, from highest to lowest priority, from
//! environment variables, the `[env.<name>]` section of `balise.toml`, its top level, and
//! these defaults. Reading and checking them is in [`load`].

pub mod load;

use std::time::Duration;

use crate::event::Level;
use crate::log::Format;

pub use load::{Asset, Files, Loaded, Migration, Mode};

/// The application's configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub environment: Environment,
    /// The interface the server listens on.
    pub host: String,
    pub port: u16,
    pub api: ApiConfig,
    /// The largest request body read, in bytes, for routes without files and without a
    /// `body_size` in `budgets.toml`.
    pub body_size: usize,
    /// How long a request may take, for routes without files and without a `timeout` in
    /// `budgets.toml`.
    pub timeout: Duration,
    /// How long a shutdown waits for requests and tasks in progress.
    pub shutdown_timeout: Duration,
    /// Where `File::store` puts files, and uploads wait in `.uploads` meanwhile.
    pub storage_dir: String,
    pub pagination: PaginationConfig,
    pub realtime: RealtimeConfig,
    pub security: SecurityConfig,
    /// Whether error responses show location, fix and cause, and keep a `5xx` as it is.
    /// Follows the environment, never set directly: on in dev and test only.
    pub error_details: bool,
    /// How logs are written: text for a terminal, JSON lines for a collector.
    pub log_format: Format,
    /// Events below this level are not written.
    pub log_level: Level,
    /// What `balise build` makes. Read by the CLI; the app never uses it.
    pub build_output: BuildOutput,
    /// How long `balise page` waits for a page to settle. Read by the CLI; the app never
    /// uses it.
    pub page_timeout: Duration,
    /// How long `balise call` waits for the answer of a route. Read by the CLI; the app
    /// never uses it.
    pub call_timeout: Duration,
    /// How long `balise call` and `balise mails` wait for a mail the app queued to be
    /// captured; zero does not wait. Read by the CLI; the app never uses it.
    pub call_settle: Duration,
    /// The settings of optional modules, by key, as their setting wrote them: `database`.
    pub modules: Vec<(&'static str, String)>,
}

/// What a module needs of the configuration to start in production, by setting: what the
/// startup refuses without it, and `config check` reports. Plumbing between the modules and
/// the app's binary.
#[doc(hidden)]
pub struct Requirement {
    /// Where it is given: `mail.from`, or for a secret its variable, `SMTP_URL`.
    pub name: &'static str,
    /// A secret is given by the deploy, which `config check` does not see: missing, it is
    /// listed there, not an error. The startup refuses it all the same.
    pub secret: bool,
    /// The error the startup raises without it.
    pub event: crate::event::Event,
}

/// What `balise build` makes, both with Docker: the production image, or the binary alone,
/// for a machine that runs it without Docker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildOutput {
    Image,
    Binary,
}

impl BuildOutput {
    /// As `balise.toml` writes it.
    pub fn name(self) -> &'static str {
        match self {
            BuildOutput::Image => "image",
            BuildOutput::Binary => "binary",
        }
    }
}

/// Where the API is served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiConfig {
    /// The prefix of every route, such as `/api`.
    pub prefix: String,
    /// When set, routes are served under `{prefix}/v{version}`.
    pub version: Option<u32>,
}

/// The subscriptions of channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RealtimeConfig {
    /// The events waiting for one connection, past which its client is too slow.
    pub buffer: usize,
    /// How often a subscription's channel handler runs again, to check it is still allowed.
    pub recheck: Duration,
    /// How often a quiet connection sends a comment line, so that proxies keep it open.
    pub heartbeat: Duration,
    /// The channels one connection may subscribe to; those past it are refused.
    pub max_channels: usize,
    /// How long a channel's source runs on once its last subscriber has left.
    pub source_linger: Duration,
}

/// What protects the app's users, whatever the route.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SecurityConfig {
    /// The origins of other sites whose pages may change data, as the app's own do:
    /// `https://app.example.com`, its front end served apart.
    pub trusted_origins: Vec<String>,
}

/// Page sizes, for routes that do not declare theirs with `page(…)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaginationConfig {
    /// Items per page when the client does not ask.
    pub per_page: u32,
    /// The most a client can ask for; a larger `per_page` is lowered to it.
    pub max_per_page: u32,
}

/// The slowest upload a route with files is expected to receive, in bytes per second: its
/// timeout grows by the time its declared files take at this rate.
pub const UPLOAD_RATE: u64 = 1024 * 1024;

/// Where the application runs. Chosen by `BALISE_ENV`, or by how the binary was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Dev,
    Test,
    Prod,
}

impl Environment {
    pub const ALL: [Environment; 3] = [Environment::Dev, Environment::Test, Environment::Prod];

    pub fn name(self) -> &'static str {
        match self {
            Environment::Dev => "dev",
            Environment::Test => "test",
            Environment::Prod => "prod",
        }
    }

    pub fn parse(name: &str) -> Option<Environment> {
        Environment::ALL.into_iter().find(|env| env.name() == name)
    }
}

impl Default for Config {
    /// The defaults of production. [`Config::defaults`] gives those of another environment.
    fn default() -> Config {
        Config::defaults(Environment::Prod)
    }
}

impl Config {
    /// Balise's defaults in this environment.
    pub fn defaults(environment: Environment) -> Config {
        Config {
            environment,
            host: "0.0.0.0".to_string(),
            port: 3000,
            api: ApiConfig {
                prefix: "/api".to_string(),
                version: None,
            },
            body_size: 2 * 1024 * 1024,
            timeout: Duration::from_secs(30),
            shutdown_timeout: Duration::from_secs(10),
            storage_dir: "storage".to_string(),
            pagination: PaginationConfig {
                per_page: 20,
                max_per_page: 100,
            },
            realtime: RealtimeConfig {
                buffer: 256,
                recheck: Duration::from_secs(60),
                heartbeat: Duration::from_secs(25),
                max_channels: 50,
                source_linger: Duration::from_secs(10),
            },
            security: SecurityConfig::default(),
            error_details: environment != Environment::Prod,
            log_format: match environment {
                Environment::Dev => Format::Text,
                Environment::Test | Environment::Prod => Format::Json,
            },
            log_level: Level::Info,
            build_output: BuildOutput::Image,
            page_timeout: Duration::from_secs(15),
            call_timeout: Duration::from_secs(15),
            call_settle: Duration::from_secs(2),
            modules: Vec::new(),
        }
    }

    /// The address to listen on: `0.0.0.0:3000`, or `[::1]:3000` for an IPv6 host.
    pub fn address(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }

    /// The value of an optional module's setting, when it is set: `database`.
    pub fn module(&self, key: &str) -> Option<&str> {
        self.modules
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, value)| value.as_str())
    }

    /// Sets an optional module's setting; called by its [`Setting::apply`].
    pub fn set_module(&mut self, key: &'static str, value: String) {
        self.modules.retain(|(k, _)| *k != key);
        self.modules.push((key, value));
    }

    /// The base path of every route: `/api`, or `/api/v1` with a version.
    pub fn api_base(&self) -> String {
        let prefix = self.api.prefix.trim_end_matches('/');
        match self.api.version {
            Some(version) => format!("{prefix}/v{version}"),
            None => prefix.to_string(),
        }
    }
}

/// How much a wrong value of a setting matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A wrong value has a safe default: in production, the default is used with a warning.
    Safe,
    /// Security or data: a wrong value always stops the startup.
    Critical,
    /// Never written in `balise.toml`: from an environment variable, or a file named by
    /// `<VARIABLE>_FILE`. Its value never appears in a message.
    Secret,
}

/// Every setting: the core's, then those of the optional modules built in, which declare
/// theirs with [`__register_setting!`](crate::__register_setting).
pub fn settings() -> Vec<&'static Setting> {
    // The linker orders the modules' settings as it likes, which changes with the build:
    // by key, what `balise explain` and `llms.txt` list is the same in every build.
    let mut modules: Vec<&'static Setting> = crate::registry::module_settings().iter().collect();
    modules.sort_by_key(|setting| setting.key);
    SETTINGS.iter().chain(modules).collect()
}

/// One setting: its key in `balise.toml`, and how to read it.
pub struct Setting {
    /// `log.level`. Its variable is `BALISE_LOG_LEVEL`.
    pub key: &'static str,
    pub kind: Kind,
    /// What a valid value looks like, as messages say it.
    pub expected: &'static str,
    /// Other variables read for it, after `BALISE_…`: `PORT`.
    pub also: &'static [&'static str],
    /// Sets the value, or says it is not valid.
    pub apply: fn(&mut Config, &load::Raw) -> bool,
    /// The value in a configuration, as `balise.toml` writes it; `None` when unset.
    pub value: fn(&Config) -> Option<String>,
}

/// Origins separated by commas, as a browser writes them in `Origin`: a scheme, a host, and a
/// port when it is not the scheme's.
fn origins(text: &str) -> Option<Vec<String>> {
    text.split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| {
            let origin = origin.trim_end_matches('/').to_ascii_lowercase();
            let host = origin
                .strip_prefix("https://")
                .or_else(|| origin.strip_prefix("http://"))?;
            let valid = !host.is_empty() && !host.contains(['/', '?', '#', '@', ' ']);
            valid.then_some(origin)
        })
        .collect()
}

/// A duration as `balise.toml` writes it: `30s`, `500ms`.
fn toml_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    match millis.is_multiple_of(1000) {
        true => format!("{}s", millis / 1000),
        false => format!("{millis}ms"),
    }
}

/// The settings of the core. Modules add theirs.
pub const SETTINGS: &[Setting] = &[
    Setting {
        key: "host",
        kind: Kind::Safe,
        expected: "an IP address or a host name, such as `0.0.0.0`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(host) if !host.is_empty() && !host.contains(char::is_whitespace) => {
                config.host = host.to_string();
                true
            }
            _ => false,
        },
        value: |config| Some(config.host.clone()),
    },
    Setting {
        key: "port",
        kind: Kind::Safe,
        expected: "a port number from 1 to 65535",
        also: &["PORT"],
        apply: |config, raw| match raw.integer().and_then(|n| u16::try_from(n).ok()) {
            Some(port) if port > 0 => {
                config.port = port;
                true
            }
            _ => false,
        },
        value: |config| Some(config.port.to_string()),
    },
    Setting {
        key: "api.prefix",
        kind: Kind::Safe,
        expected: "a path that starts with `/`, such as `/api`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(prefix) if prefix.starts_with('/') && !prefix.contains(['?', '#', ' ']) => {
                config.api.prefix = prefix.to_string();
                true
            }
            _ => false,
        },
        value: |config| Some(config.api.prefix.clone()),
    },
    Setting {
        key: "api.version",
        kind: Kind::Safe,
        expected: "a whole number from 1, such as `1` for `/api/v1`",
        also: &[],
        apply: |config, raw| match raw.integer().and_then(|n| u32::try_from(n).ok()) {
            Some(version) if version > 0 => {
                config.api.version = Some(version);
                true
            }
            _ => false,
        },
        value: |config| config.api.version.map(|v| v.to_string()),
    },
    Setting {
        key: "limits.body_size",
        kind: Kind::Safe,
        expected: "a size such as `2MB` or `512KB`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_size) {
            Some(size) if size > 0 => {
                config.body_size = size;
                true
            }
            _ => false,
        },
        value: |config| Some(crate::text::format_size(config.body_size).replace(' ', "")),
    },
    Setting {
        key: "limits.timeout",
        kind: Kind::Safe,
        expected: "a duration such as `30s`, `2m` or `500ms`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(timeout) if !timeout.is_zero() => {
                config.timeout = timeout;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.timeout)),
    },
    Setting {
        key: "shutdown.timeout",
        kind: Kind::Safe,
        expected: "a duration such as `10s` or `500ms`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(timeout) => {
                config.shutdown_timeout = timeout;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.shutdown_timeout)),
    },
    Setting {
        key: "storage.dir",
        kind: Kind::Critical,
        expected: "a folder path, such as `storage` or `/data/storage`",
        also: &[],
        apply: |config, raw| match raw.text() {
            Some(dir) if !dir.trim().is_empty() => {
                config.storage_dir = dir.to_string();
                true
            }
            _ => false,
        },
        value: |config| Some(config.storage_dir.clone()),
    },
    Setting {
        key: "pagination.per_page",
        kind: Kind::Safe,
        expected: "a whole number from 1, such as `20`",
        also: &[],
        apply: |config, raw| match raw.integer().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n > 0 => {
                config.pagination.per_page = n;
                true
            }
            _ => false,
        },
        value: |config| Some(config.pagination.per_page.to_string()),
    },
    Setting {
        key: "pagination.max_per_page",
        kind: Kind::Safe,
        expected: "a whole number from 1, such as `100`",
        also: &[],
        apply: |config, raw| match raw.integer().and_then(|n| u32::try_from(n).ok()) {
            Some(n) if n > 0 => {
                config.pagination.max_per_page = n;
                true
            }
            _ => false,
        },
        value: |config| Some(config.pagination.max_per_page.to_string()),
    },
    Setting {
        key: "realtime.buffer",
        kind: Kind::Safe,
        expected: "a whole number from 1, such as `256`",
        also: &[],
        apply: |config, raw| match raw.integer().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n > 0 => {
                config.realtime.buffer = n;
                true
            }
            _ => false,
        },
        value: |config| Some(config.realtime.buffer.to_string()),
    },
    Setting {
        key: "realtime.recheck",
        kind: Kind::Safe,
        expected: "a duration such as `60s` or `5m`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(every) if !every.is_zero() => {
                config.realtime.recheck = every;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.realtime.recheck)),
    },
    Setting {
        key: "realtime.heartbeat",
        kind: Kind::Safe,
        expected: "a duration such as `25s`, shorter than the idle timeout of the proxies in front",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(every) if !every.is_zero() => {
                config.realtime.heartbeat = every;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.realtime.heartbeat)),
    },
    Setting {
        key: "realtime.max_channels",
        kind: Kind::Safe,
        expected: "a whole number from 1, such as `50`",
        also: &[],
        apply: |config, raw| match raw.integer().and_then(|n| usize::try_from(n).ok()) {
            Some(n) if n > 0 => {
                config.realtime.max_channels = n;
                true
            }
            _ => false,
        },
        value: |config| Some(config.realtime.max_channels.to_string()),
    },
    Setting {
        key: "realtime.source_linger",
        kind: Kind::Safe,
        expected: "a duration such as `10s`, `0s` to stop a source at once",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(linger) => {
                config.realtime.source_linger = linger;
                true
            }
            None => false,
        },
        value: |config| Some(toml_duration(config.realtime.source_linger)),
    },
    Setting {
        key: "security.trusted_origins",
        // Who may act in the user's name: a wrong value never falls back to a default.
        kind: Kind::Critical,
        expected: "origins separated by commas, each `https://host` or `https://host:port`, such as `https://app.example.com`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(origins) {
            Some(origins) => {
                config.security.trusted_origins = origins;
                true
            }
            None => false,
        },
        value: |config| {
            let origins = &config.security.trusted_origins;
            (!origins.is_empty()).then(|| origins.join(", "))
        },
    },
    Setting {
        key: "log.format",
        kind: Kind::Safe,
        expected: "`text` or `json`",
        also: &[],
        apply: |config, raw| {
            config.log_format = match raw.text() {
                Some("text") => Format::Text,
                Some("json") => Format::Json,
                _ => return false,
            };
            true
        },
        value: |config| {
            Some(
                match config.log_format {
                    Format::Text => "text",
                    Format::Json => "json",
                }
                .to_string(),
            )
        },
    },
    Setting {
        key: "log.level",
        kind: Kind::Safe,
        expected: "`trace`, `debug`, `info`, `warn` or `error`",
        also: &[],
        apply: |config, raw| {
            config.log_level = match raw.text() {
                Some("trace") => Level::Trace,
                Some("debug") => Level::Debug,
                Some("info") => Level::Info,
                Some("warn") => Level::Warn,
                Some("error") => Level::Error,
                _ => return false,
            };
            true
        },
        value: |config| Some(config.log_level.name().to_string()),
    },
    Setting {
        key: "build.output",
        kind: Kind::Safe,
        expected: "`image` or `binary`",
        also: &[],
        apply: |config, raw| {
            config.build_output = match raw.text() {
                Some("image") => BuildOutput::Image,
                Some("binary") => BuildOutput::Binary,
                _ => return false,
            };
            true
        },
        value: |config| Some(config.build_output.name().to_string()),
    },
    Setting {
        key: "page.timeout",
        kind: Kind::Safe,
        expected: "a duration such as `15s` or `500ms`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(timeout) if !timeout.is_zero() => {
                config.page_timeout = timeout;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.page_timeout)),
    },
    Setting {
        key: "call.timeout",
        kind: Kind::Safe,
        expected: "a duration such as `15s` or `500ms`",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(timeout) if !timeout.is_zero() => {
                config.call_timeout = timeout;
                true
            }
            _ => false,
        },
        value: |config| Some(toml_duration(config.call_timeout)),
    },
    Setting {
        key: "call.settle",
        kind: Kind::Safe,
        expected: "a duration such as `2s` or `500ms`, or `0s` to not wait",
        also: &[],
        apply: |config, raw| match raw.text().and_then(crate::text::parse_duration) {
            Some(settle) => {
                config.call_settle = settle;
                true
            }
            None => false,
        },
        value: |config| Some(toml_duration(config.call_settle)),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_read_as_browsers_write_them() {
        assert_eq!(
            origins("https://App.example.com/, http://localhost:5173"),
            Some(vec![
                "https://app.example.com".to_string(),
                "http://localhost:5173".to_string()
            ])
        );
        assert_eq!(origins(""), Some(Vec::new()));
        assert_eq!(origins("app.example.com"), None);
        assert_eq!(origins("https://example.com/app"), None);
    }

    #[test]
    fn call_settle_takes_a_duration_and_zero_does_not_wait() {
        let setting = SETTINGS.iter().find(|s| s.key == "call.settle").unwrap();
        let mut config = Config::default();
        assert_eq!(config.call_settle, Duration::from_secs(2));
        assert!((setting.apply)(
            &mut config,
            &load::Raw::Text("500ms".into())
        ));
        assert_eq!(config.call_settle, Duration::from_millis(500));
        assert!((setting.apply)(&mut config, &load::Raw::Text("0s".into())));
        assert_eq!(config.call_settle, Duration::ZERO);
        assert_eq!((setting.value)(&config).as_deref(), Some("0s"));
        assert!(!(setting.apply)(
            &mut config,
            &load::Raw::Text("abc".into())
        ));
        assert_eq!(config.call_settle, Duration::ZERO);
    }

    #[test]
    fn the_api_base_includes_the_version_when_there_is_one() {
        let mut config = Config::default();
        assert_eq!(config.api_base(), "/api");
        config.api.version = Some(2);
        assert_eq!(config.api_base(), "/api/v2");
        config.api.prefix = "/backend/".to_string();
        assert_eq!(config.api_base(), "/backend/v2");
    }

    #[test]
    fn each_setting_reads_back_what_it_applies() {
        let config = Config::defaults(Environment::Dev);
        for setting in settings() {
            let Some(value) = (setting.value)(&config) else {
                continue;
            };
            let raw = match value.parse::<i64>() {
                Ok(n) => load::Raw::Integer(n),
                Err(_) => load::Raw::Text(value.clone()),
            };
            let mut applied = Config::defaults(Environment::Prod);
            assert!(
                (setting.apply)(&mut applied, &raw),
                "{}: {value}",
                setting.key
            );
            assert_eq!((setting.value)(&applied), Some(value), "{}", setting.key);
        }
    }

    #[test]
    fn no_setting_takes_a_tooling_variable() {
        for setting in settings() {
            let variable = load::variable_name(setting.key);
            assert!(!load::is_tooling(&variable), "{}", setting.key);
        }
    }

    #[test]
    fn defaults_follow_the_environment() {
        let dev = Config::defaults(Environment::Dev);
        let prod = Config::defaults(Environment::Prod);
        assert!(dev.error_details && !prod.error_details);
        assert_eq!(
            (dev.log_format, prod.log_format),
            (Format::Text, Format::Json)
        );
        assert_eq!(prod.address(), "0.0.0.0:3000");
    }
}
