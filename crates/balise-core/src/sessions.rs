//! The sessions `balise page --session <name>` and `balise call --session <name>` keep
//! between commands, in dev: a file per name in `.balise/dev/sessions/`, the cookies of the
//! browser or client that used it. The CLI and the app's dev build both read and write it,
//! so what is shared is the file's layout, here, for the CLI that reads it; the app writes it
//! only in dev builds.
//!
//! The file is `{"user":"ann@example.com","cookies":[["balise_session","…"]]}`: `user` is
//! who `--as` signed in, when it did.

use std::path::{Path, PathBuf};

use crate::json::{self, Value};

/// The folder of the journal's where the sessions are kept.
pub const SESSIONS: &str = "sessions";

/// The longest name of a session.
const MAX_NAME: usize = 32;

/// Whether `name` can name a session: lower-case letters, digits, `-` and `_`, up to 32,
/// since it is a file name and nothing else.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// What a session keeps.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Jar {
    /// Who `--as` signed in, when it did.
    pub user: Option<String>,
    /// The cookies, name and value, in the order they were set.
    pub cookies: Vec<(String, String)>,
}

impl Jar {
    /// The file of the session `name`, in the journal's folder `dir` (`.balise/dev`).
    pub fn path(dir: &Path, name: &str) -> PathBuf {
        dir.join(SESSIONS).join(format!("{name}.json"))
    }

    /// The session `name`, when it was kept.
    pub fn read(dir: &Path, name: &str) -> Option<Jar> {
        if !valid_name(name) {
            return None;
        }
        let bytes = std::fs::read(Self::path(dir, name)).ok()?;
        let value = json::parse(&bytes).ok()?;
        let Value::Object(fields) = &value else {
            return None;
        };
        let get = |key: &str| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let user = match get("user") {
            Some(Value::String(user)) => Some(user.clone()),
            _ => None,
        };
        let mut cookies = Vec::new();
        if let Some(Value::Array(pairs)) = get("cookies") {
            for pair in pairs {
                if let Value::Array(pair) = pair
                    && let [Value::String(name), Value::String(value)] = pair.as_slice()
                {
                    cookies.push((name.clone(), value.clone()));
                }
            }
        }
        Some(Jar { user, cookies })
    }

    /// Keeps the session as `name`.
    pub fn write(&self, dir: &Path, name: &str) -> std::io::Result<()> {
        if !valid_name(name) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        let user = self.user.clone().map_or(Value::Null, Value::String);
        let cookies = self
            .cookies
            .iter()
            .map(|(name, value)| {
                Value::Array(vec![
                    Value::String(name.clone()),
                    Value::String(value.clone()),
                ])
            })
            .collect();
        let mut out = String::new();
        json::write_value(
            &mut out,
            &Value::Object(vec![
                ("user".into(), user),
                ("cookies".into(), Value::Array(cookies)),
            ]),
        );
        let path = Self::path(dir, name);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, out)
    }

    /// The value of the `Cookie` header a request of this session carries, if it keeps any.
    pub fn header(&self) -> Option<String> {
        match self.cookies.is_empty() {
            true => None,
            false => Some(
                self.cookies
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        }
    }

    /// Applies one `Set-Cookie` header: the cookie is set, or removed when the app expires
    /// it (`Max-Age=0`) or empties it. Returns whether the jar changed.
    pub fn set(&mut self, set_cookie: &str) -> bool {
        let mut parts = set_cookie.split(';');
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            return false;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.is_empty() {
            return false;
        }
        let expired = value.is_empty()
            || parts.any(|attribute| {
                attribute
                    .trim()
                    .split_once('=')
                    .is_some_and(|(key, value)| {
                        key.eq_ignore_ascii_case("max-age")
                            && value.trim().parse::<i64>().is_ok_and(|age| age <= 0)
                    })
            });
        let before = self.cookies.clone();
        let before_user = self.user.clone();
        self.cookies.retain(|(known, _)| known != name);
        if !expired {
            self.cookies.push((name.to_string(), value.to_string()));
        }
        // Nobody is signed in once the app has taken the last cookie.
        if self.cookies.is_empty() {
            self.user = None;
        }
        before != self.cookies || (self.user.is_none() && before_user.is_some())
    }

    /// Removes every session kept in the folder `dir`: the database they point to is gone.
    pub fn forget_all(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.join(SESSIONS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_a_file_name_and_nothing_else() {
        assert!(valid_name("ann"));
        assert!(valid_name("a-b_9"));
        assert!(!valid_name(""));
        assert!(!valid_name("../x"));
        assert!(!valid_name("Ann"));
        assert!(!valid_name(&"a".repeat(33)));
    }

    #[test]
    fn cookies_are_set_replaced_and_removed_as_the_app_says() {
        let mut jar = Jar::default();
        assert!(jar.set("balise_session=abc; Path=/; HttpOnly; SameSite=Lax"));
        assert!(jar.set("other=1; Path=/"));
        assert_eq!(jar.header().as_deref(), Some("balise_session=abc; other=1"));
        assert!(jar.set("balise_session=def; Path=/; Max-Age=3600"));
        assert_eq!(jar.header().as_deref(), Some("other=1; balise_session=def"));
        assert!(jar.set("balise_session=; Path=/; Max-Age=0"));
        assert_eq!(jar.header().as_deref(), Some("other=1"));
        assert!(!jar.set("nothing"));
    }

    #[test]
    fn nobody_is_signed_in_once_the_app_takes_the_last_cookie() {
        let mut jar = Jar {
            user: Some("ann".into()),
            cookies: Vec::new(),
        };
        jar.set("balise_session=abc; Path=/");
        assert_eq!(jar.user.as_deref(), Some("ann"));
        assert!(jar.set("balise_session=; Path=/; Max-Age=0"));
        assert_eq!(jar.user, None);
        assert!(jar.cookies.is_empty());
    }

    #[test]
    fn a_session_is_kept_in_a_file_and_read_again() {
        let dir = std::env::temp_dir().join(format!("balise-jar-{}", std::process::id()));
        let mut jar = Jar {
            user: Some("ann@example.com".into()),
            ..Jar::default()
        };
        jar.set("balise_session=abc; Path=/");
        jar.write(&dir, "ann").unwrap();
        assert_eq!(Jar::read(&dir, "ann"), Some(jar));
        assert_eq!(Jar::read(&dir, "bob"), None);
        assert_eq!(Jar::read(&dir, "../ann"), None);
        Jar::forget_all(&dir);
        assert_eq!(Jar::read(&dir, "ann"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
