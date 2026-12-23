//! `./app user create` and `./app user password` on the binary of a new project, built as
//! for production: while the app serves, through a pipe and at a terminal. On PostgreSQL too
//! when `TEST_BALISE_DOCKER` is set, which needs Docker and the network.

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use balise_cli::{Context, System, run};

/// Every wait ends here at the latest.
const BOUND: Duration = Duration::from_secs(60);

fn balise(cwd: &Path, args: &[&str]) {
    let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    let mut input: &[u8] = b"";
    let mut asked = Vec::new();
    let mut context = Context {
        cwd: cwd.to_path_buf(),
        interactive: false,
        input: &mut input,
        output: &mut asked,
        color: false,
        machine: &System,
        passthrough: false,
    };
    let (out, code) = run(&args, &mut context);
    assert_eq!(code, 0, "{out}");
}

fn edit(path: &Path, old: &str, new: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(old), "{old} in {text}");
    std::fs::write(path, text.replacen(old, new, 1)).unwrap();
}

/// The binary of a new project by username on `engine`, whose sign-up is closed and whose
/// user model has a required field more.
fn built(engine: &str) -> PathBuf {
    static TARGET: Once = Once::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let target = workspace.join("target/new-projects");
    TARGET.call_once(|| {
        // SAFETY: set once, before any test of this file runs cargo.
        unsafe { std::env::set_var("CARGO_TARGET_DIR", &target) };
    });
    let name = support::unique(&format!("accounts-{engine}"));
    let cwd = support::temp("balise-accounts-tests").join(engine);
    let _ = std::fs::remove_dir_all(&cwd);
    std::fs::create_dir_all(&cwd).unwrap();
    let path = workspace.to_str().unwrap();
    let args = [
        "new",
        &name,
        "--db",
        engine,
        "--no-front",
        "--auth",
        "username",
        "--balise-path",
        path,
    ];
    balise(&cwd, &args);
    let root = cwd.join(&name);
    edit(
        &root.join("src/users/model.rs"),
        "    pub created_at: DateTime,",
        "    #[field(length(min = 2, max = 40))]\n    pub display_name: String,\n    pub created_at: DateTime,",
    );
    let routes = root.join("src/auth/mod.rs");
    let text = std::fs::read_to_string(&routes).unwrap();
    let start = text.find("/// A new account, signed in at once").unwrap();
    let end = text.find("#[post(\"/auth/sign-in\")]").unwrap();
    let closed = format!("{}{}", &text[..start], &text[end..]).replace(
        "use crate::users::model::{CurrentUser, NewUser, User};\nuse api::{CurrentUserView, SignIn, SignUp};",
        "use crate::users::model::{CurrentUser, User};\nuse api::{CurrentUserView, SignIn};",
    );
    // A channel of a signed-in user, to see its subscription close.
    let followed = "#[channel(\"/auth/events\")]\nasync fn events(_user: CurrentUser) -> Result<Channel<CurrentUserView>> {\n    Ok(Channel::open())\n}\n";
    std::fs::write(&routes, format!("{closed}\n{followed}")).unwrap();
    // The dataset of dev creates a user too.
    edit(
        &root.join("src/seeds/dev.rs"),
        "username: \"ann\".into(),",
        "username: \"ann\".into(),\n            display_name: \"Ann\".into(),",
    );
    balise(&root, &["migrate", "freeze"]);
    let built = Command::new("cargo")
        .args(["build", "--quiet"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    target.join("debug").join(name)
}

/// Where the binary runs: its own database, and the configuration of its environment.
struct App {
    binary: PathBuf,
    folder: PathBuf,
    database: Option<String>,
}

impl App {
    fn new(binary: PathBuf, test: &str, database: Option<String>) -> App {
        let folder = support::temp("balise-accounts-runs").join(test);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        App {
            binary,
            folder,
            database,
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .current_dir(&self.folder)
            .env("BALISE_SESSION_CACHE", "1s")
            .env("BALISE_REALTIME_RECHECK", "1s")
            .env_remove("BALISE_ENV")
            .env_remove("DATABASE_URL");
        if let Some(database) = &self.database {
            command.env("DATABASE_URL", database);
        }
        command
    }

    /// Runs a command to its end, `input` on its stdin.
    fn piped(&self, args: &[&str], input: &str) -> Output {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A command that refuses its arguments closes its stdin unread.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn migrate(&self) {
        let migrated = self.piped(&["migrate"], "");
        assert!(migrated.status.success(), "{migrated:?}");
    }
}

/// The app serving, until dropped.
struct Serving {
    child: Child,
    port: u16,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

impl Serving {
    fn start(app: &App) -> Serving {
        let port = free_port();
        let child = app
            .command(&[])
            .env("BALISE_PORT", port.to_string())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let serving = Serving { child, port };
        let started = Instant::now();
        while TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err() {
            assert!(started.elapsed() < BOUND, "the app does not listen");
            std::thread::sleep(Duration::from_millis(50));
        }
        serving
    }

    /// The whole response of one request.
    fn call(&self, method: &str, path: &str, cookie: &str, body: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        let request = format!(
            "{method} /api{path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCookie: {cookie}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    /// A subscription to the channel of `path`, once it is accepted.
    fn subscribe(&self, path: &str, cookie: &str) -> BufReader<TcpStream> {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        stream.set_read_timeout(Some(BOUND)).unwrap();
        let request =
            format!("GET /api{path} HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut live = BufReader::new(stream);
        until(&mut live, "\"subscribed\":true");
        live
    }

    fn sign_in(&self, password: &str) -> String {
        let body = format!(r#"{{"username":"ann","password":"{password}"}}"#);
        self.call("POST", "/auth/sign-in", "", &body)
    }
}

/// Reads a subscription until a line holds `text`.
fn until(live: &mut BufReader<TcpStream>, text: &str) {
    let started = Instant::now();
    let mut line = String::new();
    while !line.contains(text) {
        line.clear();
        let read = live.read_line(&mut line).unwrap();
        assert!(
            read > 0 && started.elapsed() < BOUND,
            "no `{text}` on the subscription"
        );
    }
}

fn status(response: &str) -> &str {
    response.split(' ').nth(1).unwrap_or_default()
}

fn session_of(response: &str) -> String {
    response
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: __Host-balise_session="))
        .map(|rest| {
            format!(
                "__Host-balise_session={}",
                rest.split(';').next().unwrap_or_default()
            )
        })
        .unwrap_or_else(|| panic!("no session in {response}"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Both commands, from a pipe, while the app serves.
fn accounts_from_the_command_line(app: &App) {
    app.migrate();
    let serving = Serving::start(app);
    let closed = serving.call("POST", "/auth/sign-up", "", "{}");
    assert_eq!(status(&closed), "404", "{closed}");

    let create = [
        "user",
        "create",
        "ann",
        "--display-name",
        "Ann",
        "--password-stdin",
    ];
    let created = app.piped(&create, "correct horse\n");
    assert!(created.status.success(), "{created:?}");
    assert_eq!(text(&created.stdout), "✓ Account created for ann.\n");
    assert!(!text(&created.stderr).contains("correct"), "{created:?}");

    let signed_in = serving.sign_in("correct horse");
    assert_eq!(status(&signed_in), "200", "{signed_in}");
    let session = session_of(&signed_in);
    let me = serving.call("GET", "/auth/me", &session, "");
    assert_eq!(status(&me), "200", "{me}");
    let mut live = serving.subscribe("/auth/events", &session);
    for _ in 0..10 {
        serving.sign_in("a wrong guess");
    }
    assert_eq!(status(&serving.sign_in("correct horse")), "429");

    let change = ["user", "password", "ann", "--password-stdin"];
    let changed = app.piped(&change, "battery staple\n");
    assert!(changed.status.success(), "{changed:?}");
    let said = text(&changed.stdout);
    assert_eq!(said.lines().count(), 1, "{said}");
    assert!(
        said.starts_with("✓ Password changed for ann. Its sessions end within 1s"),
        "{said}"
    );
    assert!(
        said.contains("Its open subscriptions close within 2s (`realtime.recheck`)."),
        "{said}"
    );
    assert!(!text(&changed.stderr).contains("battery"), "{changed:?}");

    // The new password works at once, the old session ends within `session.cache`.
    let new = serving.sign_in("battery staple");
    assert_eq!(status(&new), "200", "{new}");
    let started = Instant::now();
    while status(&serving.call("GET", "/auth/me", &session, "")) != "401" {
        assert!(started.elapsed() < BOUND, "the old session stays");
        std::thread::sleep(Duration::from_millis(100));
    }

    // The subscription of the session, open meanwhile, is closed by its recheck.
    until(&mut live, "AUTH0004");

    // What the binary does not take is named, never what followed: it may be a password.
    for (args, code) in [
        (&["user"][..], "CFG0019"),
        (&["user", "s3cret"], "CFG0019"),
        (&["user", "password", "ann", "s3cret"], "CFG0019"),
        (&["user", "password", "--password=s3cret"], "CFG0019"),
        (&["changepassword", "ann", "s3cret"], "CFG0008"),
    ] {
        let refused = app.piped(args, "");
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let said = text(&refused.stderr);
        assert!(said.contains(code), "{args:?}: {said}");
        assert!(!said.contains("s3cret"), "{args:?}: {said}");
        assert!(refused.stdout.is_empty(), "{refused:?}");
    }
    // Help that is asked for is read through a pipe.
    for (args, usage) in [
        (&["user", "--help"][..], "./app user create"),
        (&["user", "create", "--help"], "./app user create"),
        (&["user", "password", "--help"], "./app user password"),
    ] {
        let help = app.piped(args, "");
        assert!(help.status.success(), "{help:?}");
        assert!(help.stderr.is_empty(), "{help:?}");
        assert!(text(&help.stdout).contains(usage), "{help:?}");
    }
}

/// The binary on SQLite, built once for the tests of this file.
fn sqlite() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| built("sqlite")).clone()
}

#[test]
fn accounts_are_made_from_the_command_line() {
    let app = App::new(sqlite(), "served", None);
    accounts_from_the_command_line(&app);
    // A command applies no migration: on a database that lacks one, it stops.
    let empty = App::new(sqlite(), "empty", None);
    let refused = empty.piped(
        &["user", "password", "ann", "--password-stdin"],
        "correct horse\n",
    );
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    assert!(text(&refused.stderr).contains("DB0043"), "{refused:?}");
    assert!(refused.stdout.is_empty(), "{refused:?}");
}

#[test]
fn a_missing_value_without_a_terminal_is_an_error() {
    let app = App::new(sqlite(), "missing", None);
    app.migrate();
    for args in [&["user", "create"][..], &["user", "password"]] {
        // A pipe that stays open and is never written: reading it would never end.
        let mut child = app
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let started = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if started.elapsed() > BOUND {
                let _ = child.kill();
                panic!("{args:?} waits");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = child.wait_with_output().unwrap();
        drop(stdin);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(text(&output.stderr).contains("AUTH0009"), "{output:?}");
    }
}

/// A terminal of its own for a command, as a person has one.
#[cfg(unix)]
mod terminal {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    use super::BOUND;

    pub struct Terminal {
        master: File,
        /// Kept open: the settings of the terminal are read on it.
        slave: OwnedFd,
        pub child: Child,
        /// Everything the terminal showed.
        pub shown: String,
        read: usize,
    }

    impl Terminal {
        /// Runs `command` with a terminal as its stdin and stderr; its stdout stays apart.
        pub fn run(mut command: Command) -> Terminal {
            let (mut master, mut slave) = (0, 0);
            // SAFETY: two valid places for the descriptors, and no settings of its own.
            let opened = unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
            // SAFETY: `openpty` gave both, owned here from now on.
            let (master, slave) =
                unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
            command
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::piped());
            // SAFETY: only async-signal-safe calls between `fork` and `exec`.
            unsafe {
                command.pre_exec(|| {
                    // Its controlling terminal, so that Ctrl-C reaches it.
                    libc::setsid();
                    libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                    Ok(())
                });
            }
            Terminal {
                master,
                slave,
                child: command.spawn().unwrap(),
                shown: String::new(),
                read: 0,
            }
        }

        /// Waits until `prompt` shows, after what was waited for before.
        pub fn wait_for(&mut self, prompt: &str) {
            let started = Instant::now();
            loop {
                if let Some(at) = self.shown[self.read..].find(prompt) {
                    self.read += at + prompt.len();
                    return;
                }
                assert!(
                    started.elapsed() < BOUND,
                    "no `{prompt}` in {:?}",
                    self.shown
                );
                let mut poll = libc::pollfd {
                    fd: self.master.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid `pollfd`.
                if unsafe { libc::poll(&mut poll, 1, 100) } > 0 {
                    let mut bytes = [0; 4096];
                    let read = self.master.read(&mut bytes).unwrap();
                    self.shown
                        .push_str(&String::from_utf8_lossy(&bytes[..read]));
                }
            }
        }

        pub fn type_in(&mut self, keys: &str) {
            self.master.write_all(keys.as_bytes()).unwrap();
        }

        /// Whether what is typed shows.
        pub fn echoes(&self) -> bool {
            // SAFETY: a struct of integers, filled by `tcgetattr` on an open terminal.
            let mut settings: libc::termios = unsafe { std::mem::zeroed() };
            let read = unsafe { libc::tcgetattr(self.slave.as_raw_fd(), &mut settings) };
            assert_eq!(read, 0);
            settings.c_lflag & libc::ECHO != 0
        }

        /// The exit code and the stdout of the command.
        pub fn end(mut self) -> (Option<i32>, String) {
            let started = Instant::now();
            let status = loop {
                if let Some(status) = self.child.try_wait().unwrap() {
                    break status;
                }
                if started.elapsed() > BOUND {
                    let _ = self.child.kill();
                    panic!("the command does not end: {:?}", self.shown);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            let mut stdout = String::new();
            let mut pipe = self.child.stdout.take().unwrap();
            pipe.read_to_string(&mut stdout).unwrap();
            (status.code(), stdout)
        }
    }
}

#[cfg(unix)]
#[test]
fn a_password_typed_at_a_terminal_is_never_shown() {
    let app = App::new(sqlite(), "typed", None);
    app.migrate();
    let mut terminal = terminal::Terminal::run(app.command(&["user", "create"]));
    terminal.wait_for("Username: ");
    terminal.type_in("ann\n");
    terminal.wait_for("Password (8 to 128 characters): ");
    assert!(!terminal.echoes());
    terminal.type_in("correct horse\n");
    terminal.wait_for("Password again: ");
    terminal.type_in("correct horse\n");
    terminal.wait_for("display_name: ");
    assert!(terminal.echoes());
    terminal.type_in("Ann\n");
    // The line of the answer is shown back, then the command ends.
    terminal.wait_for("Ann\r\n");
    assert!(!terminal.shown.contains("correct"), "{:?}", terminal.shown);
    let (code, stdout) = terminal.end();
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "✓ Account created for ann.\n");

    // Ctrl-C at a password gives the terminal its echo back.
    let mut terminal = terminal::Terminal::run(app.command(&["user", "password", "ann"]));
    terminal.wait_for("New password (8 to 128 characters): ");
    assert!(!terminal.echoes());
    terminal.type_in("half a passw\u{3}");
    let started = Instant::now();
    while terminal.child.try_wait().unwrap().is_none() {
        assert!(started.elapsed() < BOUND, "Ctrl-C does not stop it");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(terminal.echoes(), "the echo stays off");
    let (code, stdout) = terminal.end();
    assert_eq!((code, stdout.as_str()), (Some(130), ""));
}

/// Removes the container, whatever happens to the test.
struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-fv", &self.0]).output();
    }
}

#[test]
fn accounts_are_made_from_the_command_line_on_postgresql() {
    if std::env::var_os("TEST_BALISE_DOCKER").is_none() {
        eprintln!("skipped: set TEST_BALISE_DOCKER");
        return;
    }
    let binary = built("postgres");
    // The image of the project's own `compose.yaml`.
    let compose = include_str!("../template/compose.yaml.tpl");
    let image = compose
        .lines()
        .find_map(|line| line.trim().strip_prefix("image: postgres:"))
        .unwrap();
    let container = Container(support::unique("balise-accounts-postgres"));
    let started = Command::new("docker")
        .args(["run", "-d", "--rm", "--name", &container.0])
        .args(["-e", "POSTGRES_PASSWORD=balise", "-p", "127.0.0.1::5432"])
        .arg(format!("postgres:{image}"))
        .output()
        .unwrap();
    assert!(started.status.success(), "{started:?}");
    let port = Command::new("docker")
        .args(["port", &container.0, "5432/tcp"])
        .output()
        .unwrap();
    let port = text(&port.stdout);
    let port = port
        .lines()
        .next()
        .and_then(|line| line.rsplit(':').next())
        .unwrap();
    let waiting = Instant::now();
    // Over TCP: the server that initializes the database listens on its socket only.
    while !Command::new("docker")
        .args(["exec", &container.0, "pg_isready", "-h", "127.0.0.1"])
        .output()
        .unwrap()
        .status
        .success()
    {
        assert!(waiting.elapsed() < BOUND, "PostgreSQL is not ready");
        std::thread::sleep(Duration::from_millis(200));
    }
    let url = format!("postgres://postgres:balise@127.0.0.1:{port}/postgres?sslmode=disable");
    let app = App::new(binary, "postgres", Some(url));
    accounts_from_the_command_line(&app);
}
