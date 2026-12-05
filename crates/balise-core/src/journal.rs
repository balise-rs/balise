//! The dev journal: in dev builds, every event, and what routing decided for each request,
//! appended as JSON lines to `.balise/dev/journal.jsonl` in the project. `balise logs` and
//! `balise trace` read it, whether the app runs or not, across its restarts.
//!
//! Only the file's layout is compiled everywhere, for the CLI that reads it; the writer is
//! behind the `dev` feature, so a production build does not even check whether to write.
//!
//! Each line is one record: `{"kind":"event","ms":…,"text":"…","event":{…}}`, the event as
//! the JSON logs write it and as text; `{"kind":"route","ms":…,"request_id":…,…}`; or
//! `{"kind":"mail","ms":…,"to":…,"subject":…,…}`, a mail captured instead of sent; or
//! `{"kind":"mail_queued","ms":…,"request_id":…,"message_id":…,"to":…}`, a mail a request
//! queued, written before its commit: the `mail` record with the same `message_id` follows
//! a few ms after the response, and never does when the request fails.
//!
//! `balise audit` runs the tests with the `dev` feature and [`AUDIT`] naming another file:
//! the tests write their journal there, each record with the test it ran for, along with
//! what each request measured and how each test ended.

/// The journal's folder, in the project.
pub const DIR: &str = ".balise/dev";
/// The current file, and the previous one: past this size, the current one replaces it.
pub const FILE: &str = "journal.jsonl";
pub const PREVIOUS: &str = "journal.1.jsonl";
pub const MAX_SIZE: u64 = 4 * 1024 * 1024;
/// The folder of the journal's where `balise page` leaves what a rendering asks, a file per
/// rendering named by its token, which the app reads and removes.
pub const PAGES: &str = "pages";

/// The variable that names the file a test run of `balise audit` writes, from the project.
pub const AUDIT: &str = "BALISE_AUDIT";
/// The variable that asks the tests of `balise audit --scale` for a template filled with
/// this many rows in each table that declares no size.
pub const AUDIT_SCALE: &str = "BALISE_AUDIT_SCALE";

#[cfg(feature = "dev")]
pub use writer::{audit, auditing, event, folder, open, read, record, route, testing};

#[cfg(feature = "dev")]
mod writer {
    use std::fs::{File, OpenOptions};
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    use super::{DIR, FILE, MAX_SIZE, PREVIOUS};
    use crate::event::{Event, Level};
    use crate::json::{Number, Value, write_string, write_value};
    use crate::log::{REDACTED, is_secret};

    struct Journal {
        path: PathBuf,
        /// Whether it is a test run's for `balise audit`: never rotated, each record with
        /// its test.
        audit: bool,
        file: Option<File>,
        written: u64,
    }

    static JOURNAL: OnceLock<Mutex<Journal>> = OnceLock::new();

    thread_local! {
        /// The test running on this thread, during an audit.
        static TEST: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    }

    /// Starts writing in the project at `root`. Until then, nothing is written.
    pub fn open(root: &Path) {
        let _ = JOURNAL.set(Mutex::new(Journal {
            path: root.join(DIR).join(FILE),
            audit: false,
            file: None,
            written: 0,
        }));
    }

    /// In a test run of `balise audit`, starts writing in the file [`AUDIT`](super::AUDIT)
    /// names; whether it does.
    pub fn audit() -> bool {
        let Some(path) = std::env::var_os(super::AUDIT) else {
            return false;
        };
        let _ = JOURNAL.set(Mutex::new(Journal {
            path: PathBuf::from(path),
            audit: true,
            file: None,
            written: 0,
        }));
        auditing()
    }

    /// Whether the journal is a test run's for `balise audit`.
    pub fn auditing() -> bool {
        JOURNAL
            .get()
            .is_some_and(|journal| journal.lock().unwrap_or_else(|e| e.into_inner()).audit)
    }

    /// The test that runs on this thread from now, during an audit; `None` once it ends.
    pub fn testing(name: Option<&'static str>) {
        TEST.with(|test| test.set(name));
    }

    /// The journal's folder in the project, once it is open; not during an audit.
    pub fn folder() -> Option<PathBuf> {
        let journal = JOURNAL.get()?.lock().unwrap_or_else(|e| e.into_inner());
        match journal.audit {
            true => None,
            false => journal.path.parent().map(Path::to_path_buf),
        }
    }

    /// Records what a module keeps in the journal: `{"kind":"mail",…}`.
    pub fn record(record: &Value) {
        let mut line = String::new();
        write_value(&mut line, record);
        append(&line);
    }

    /// The records of the journal, oldest first, those of the previous file included.
    pub fn read() -> Vec<Value> {
        let Some(journal) = JOURNAL.get() else {
            return Vec::new();
        };
        let path = journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .path
            .clone();
        [path.with_file_name(PREVIOUS), path]
            .iter()
            .filter_map(|path| std::fs::read(path).ok())
            .flat_map(|bytes| {
                bytes
                    .split(|b| *b == b'\n')
                    .filter_map(|line| crate::json::parse(line).ok())
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Records an event; `trace` ones are too many to keep.
    pub fn event(event: &Event) {
        if event.level == Level::Trace {
            return;
        }
        let mut line = String::from(r#"{"kind":"event","ms":"#);
        line.push_str(&event.time_ms.to_string());
        line.push_str(r#","text":"#);
        write_string(&mut line, &event.render_text(false));
        line.push_str(r#","event":"#);
        line.push_str(&event.render_json());
        line.push('}');
        append(&line);
    }

    /// Records what routing decided for a request: the route, its parameters and limits.
    #[allow(clippy::too_many_arguments)]
    pub fn route(
        time_ms: u64,
        request_id: &str,
        method: &str,
        path: &str,
        query: &str,
        route: &crate::registry::Route,
        params: &[(String, String)],
        limits: &crate::limits::Limits,
    ) {
        let text = |text: &str| Value::String(text.to_string());
        let count = |n: u64| Value::Number(Number::Unsigned(n));
        let shown = |name: &str, value: &str| match is_secret(name) {
            true => text(REDACTED),
            false => text(value),
        };
        let query = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                match is_secret(name) {
                    true => format!("{name}={REDACTED}"),
                    false => format!("{name}={value}"),
                }
            })
            .collect::<Vec<_>>()
            .join("&");
        let record = Value::Object(vec![
            ("kind".into(), text("route")),
            ("ms".into(), count(time_ms)),
            ("request_id".into(), text(request_id)),
            ("method".into(), text(method)),
            ("path".into(), text(path)),
            ("query".into(), text(&query)),
            ("route".into(), text(route.path)),
            ("handler".into(), text(&route.handler_name())),
            ("location".into(), text(&route.location())),
            (
                "params".into(),
                Value::Object(
                    params
                        .iter()
                        .map(|(name, value)| (name.clone(), shown(name, value)))
                        .collect(),
                ),
            ),
            ("body_size".into(), count(limits.body_size as u64)),
            (
                "timeout_ms".into(),
                count(limits.timeout.as_millis() as u64),
            ),
        ]);
        let mut line = String::new();
        write_value(&mut line, &record);
        append(&line);
    }

    /// Appends a line; past `MAX_SIZE`, the file becomes the previous one. The app and the
    /// supervisor both write: each line is one write, appended. During an audit, the line
    /// says its test, and the file is never rotated: the test binaries of a run each append.
    fn append(line: &str) {
        let Some(journal) = JOURNAL.get() else {
            return;
        };
        let mut journal = journal.lock().unwrap_or_else(|e| e.into_inner());
        let journal = &mut *journal;
        let path = journal.path.clone();
        let mut line = line.to_string();
        if journal.audit
            && let Some(test) = TEST.with(|test| test.get())
            && line.ends_with('}')
        {
            line.pop();
            line.push_str(r#","test":"#);
            write_string(&mut line, test);
            line.push('}');
        }
        if !journal.audit && journal.written > MAX_SIZE {
            journal.written = 0;
            journal.file = None;
            // Another process may have rotated it already.
            if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_SIZE) {
                let _ = std::fs::rename(&path, path.with_file_name(PREVIOUS));
            }
        }
        if journal.file.is_none() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            journal.file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .ok();
            journal.written = std::fs::metadata(&path).map_or(0, |meta| meta.len());
        }
        let Some(file) = journal.file.as_mut() else {
            return;
        };
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        if file.write_all(&bytes).is_ok() {
            journal.written += bytes.len() as u64;
        }
    }
}
