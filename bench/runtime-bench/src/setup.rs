//! What the load runs against: the project `balise new` creates, built for production with
//! `balise build`, its database in PostgreSQL filled to a volume, and the app started.
//!
//! Each runs on cores of its own, so that they do not measure each other: on this
//! benchmark's machine, an i9-12900K, the app on four performance cores (CPUs 0 to 7 with
//! their second threads), PostgreSQL on the four others (8 to 15), the load on the
//! efficiency cores (16 to 23).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const APP_CPUS: &str = "0-7";
pub const POSTGRES_CPUS: &str = "8-15";
pub const LOAD_CPUS: &str = "16-23";

const POSTGRES: &str = "runtime-bench-postgres";
pub const POSTGRES_PORT: &str = "55434";
pub const APP_PORT: u16 = 3458;

/// The project, its production binary, and its dev binary, which loads the dataset `dev`.
pub struct Project {
    pub root: PathBuf,
    pub binary: PathBuf,
    pub dev: PathBuf,
}

/// Creates the project in `root` unless it is there, freezes its migrations, builds it.
pub fn project(root: &Path, cli: &Path, repository: &Path) -> Result<Project, String> {
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the project needs a folder name")?
        .to_string();
    if !root.join("Cargo.toml").is_file() {
        let parent = root.parent().ok_or("the project needs a parent folder")?;
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let repository = repository.display().to_string();
        let args = [
            "new",
            &name,
            "--front",
            "react",
            "--no-input",
            "--balise-path",
            &repository,
        ];
        balise(cli, parent, &args, &[])?;
        relations(root)?;
    }
    let frozen = fs::read_dir(root.join("migrations"))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .any(|entry| entry.file_name() != "draft")
        })
        .unwrap_or(false);
    if !frozen {
        balise(cli, root, &["migrate"], &[])?;
        balise(cli, root, &["migrate", "freeze"], &[])?;
    }
    println!("building {name} for production…");
    balise(cli, root, &["build"], &[("BALISE_BUILD_OUTPUT", "binary")])?;
    run_ok(
        Command::new("cargo")
            .args(["build", "--features", "dev", "--quiet"])
            .current_dir(root),
    )?;
    Ok(Project {
        binary: root.join("target/balise").join(&name),
        dev: root.join("target/debug").join(&name),
        root: root.to_path_buf(),
    })
}

/// PostgreSQL in a container of its own, with `pg_stat_statements`, removed when dropped.
pub struct Postgres;

impl Postgres {
    pub fn start(settings: &[String]) -> Result<Postgres, String> {
        let _ = Command::new("docker").args(["rm", "-f", POSTGRES]).output();
        // On the host's network: a published port would add Docker's proxy to each round
        // trip.
        let port = format!("port={POSTGRES_PORT}");
        run_ok(
            Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "-d",
                    "--name",
                    POSTGRES,
                    "--cpuset-cpus",
                    POSTGRES_CPUS,
                    "--network",
                    "host",
                    "-e",
                    "POSTGRES_PASSWORD=balise",
                    "postgres:18",
                    "-c",
                    "listen_addresses=127.0.0.1",
                    "-c",
                    &port,
                    "-c",
                    "shared_preload_libraries=pg_stat_statements",
                ])
                .args(settings.iter().flat_map(|setting| ["-c", setting])),
        )?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut ready = Command::new("docker");
        ready.args([
            "exec",
            POSTGRES,
            "pg_isready",
            "-U",
            "postgres",
            "-h",
            "127.0.0.1",
            "-p",
            POSTGRES_PORT,
        ]);
        while run_ok(&mut ready).is_err() {
            if Instant::now() > deadline {
                return Err("PostgreSQL does not start".to_string());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(Postgres)
    }

    /// An empty database, and its URL.
    pub fn database(&self, name: &str) -> Result<String, String> {
        self.sql(
            "postgres",
            &format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        )?;
        self.sql("postgres", &format!("CREATE DATABASE {name}"))?;
        self.sql(name, "CREATE EXTENSION pg_stat_statements")?;
        Ok(format!(
            "postgres://postgres:balise@127.0.0.1:{POSTGRES_PORT}/{name}"
        ))
    }

    /// Runs `sql` on `database`: its rows, one per line, columns separated by `|`.
    pub fn sql(&self, database: &str, sql: &str) -> Result<String, String> {
        let out = Command::new("docker")
            .args([
                "exec",
                POSTGRES,
                "psql",
                "-U",
                "postgres",
                "-p",
                POSTGRES_PORT,
            ])
            .args(["-h", "127.0.0.1", "-d", database])
            .args(["-v", "ON_ERROR_STOP=1", "-qAtc", sql])
            .output()
            .map_err(|e| format!("psql: {e}"))?;
        match out.status.success() {
            true => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
            false => Err(format!(
                "psql: {sql}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )),
        }
    }

    /// Each statement since the last [`Postgres::statements`]: its calls, its mean time in
    /// milliseconds, its text.
    pub fn detail(&self, database: &str) -> Result<Vec<(u64, f64, String)>, String> {
        let rows = self.sql(
            database,
            "SELECT calls, mean_exec_time, left(regexp_replace(query, '\\s+', ' ', 'g'), 110) \
             FROM pg_stat_statements \
             WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             AND query NOT LIKE '%pg_stat_statements%' ORDER BY calls DESC, query",
        )?;
        Ok(rows
            .lines()
            .filter_map(|row| {
                let mut columns = row.splitn(3, '|');
                Some((
                    columns.next()?.parse().ok()?,
                    columns.next()?.parse().ok()?,
                    columns.next()?.to_string(),
                ))
            })
            .collect())
    }

    /// The statements the database ran since the last call, `BEGIN` and `COMMIT` included.
    pub fn statements(&self, database: &str) -> Result<u64, String> {
        let calls = self.sql(
            database,
            "SELECT coalesce(sum(calls), 0) FROM pg_stat_statements \
             WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             AND query NOT LIKE '%pg_stat_statements%'",
        )?;
        self.sql(database, "SELECT pg_stat_statements_reset()")?;
        calls.parse().map_err(|_| format!("statements: {calls}"))
    }
}

impl Drop for Postgres {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", POSTGRES]).output();
    }
}

/// The dataset `dev`, loaded by the dev binary, then `rows` orders: one in ten the signed-in
/// user's, the others shared by a user for every hundred, made by PostgreSQL from those of
/// the dataset, each with `LINES` lines of `PRODUCTS` products. Ids are UUIDv7, as the app
/// makes them.
pub fn fill(
    project: &Project,
    postgres: &Postgres,
    database: &str,
    url: &str,
    rows: u64,
) -> Result<(), String> {
    run_ok(
        Command::new(&project.dev)
            .args(["seed", "dev"])
            .current_dir(&project.root)
            .env("DATABASE_URL", url),
    )?;
    let users = (rows / 100).max(1);
    let columns = |table: &str| -> Result<Vec<String>, String> {
        let names = postgres.sql(
            database,
            &format!(
                "SELECT column_name FROM information_schema.columns WHERE table_name = '{table}' \
                 ORDER BY ordinal_position"
            ),
        )?;
        Ok(names.lines().map(str::to_string).collect())
    };
    let users_columns = columns("users")?;
    let made: Vec<String> = users_columns
        .iter()
        .map(|column| match column.as_str() {
            "id" => "uuidv7()".to_string(),
            "email" => "'user' || g || '@example.com'".to_string(),
            other => format!("u.{other}"),
        })
        .collect();
    postgres.sql(
        database,
        &format!(
            "INSERT INTO users ({}) SELECT {} FROM users u, generate_series(1, {users}) g \
             WHERE u.email = 'ann@example.com'",
            users_columns.join(", "),
            made.join(", ")
        ),
    )?;
    let orders_columns = columns("orders")?;
    let made: Vec<String> = orders_columns
        .iter()
        .map(|column| match column.as_str() {
            "id" => "uuidv7()".to_string(),
            "user_id" => {
                format!("CASE WHEN g % 10 = 0 THEN o.user_id ELSE others.ids[1 + g % {users}] END")
            }
            "created_at" | "updated_at" => "now() - g * interval '1 second'".to_string(),
            other => format!("o.{other}"),
        })
        .collect();
    postgres.sql(
        database,
        &format!(
            "INSERT INTO orders ({}) SELECT {} FROM (SELECT * FROM orders LIMIT 1) o, \
             (SELECT array_agg(id) AS ids FROM users WHERE email <> 'ann@example.com') others, \
             generate_series(1, {rows}) g",
            orders_columns.join(", "),
            made.join(", ")
        ),
    )?;
    // Each order's lines, of products drawn among `PRODUCTS`: the orders of a page share
    // few of them.
    postgres.sql(
        database,
        &format!(
            "INSERT INTO products (id, name, price_cents, created_at) \
             SELECT uuidv7(), 'Product ' || g, 100 + g, now() FROM generate_series(1, {PRODUCTS}) g"
        ),
    )?;
    lines(postgres, database)?;
    postgres.sql(database, "VACUUM ANALYZE")?;
    Ok(())
}

/// `LINES` lines for each order that has none: those of the volume, then those the scenarios
/// read, which they create.
pub fn lines(postgres: &Postgres, database: &str) -> Result<(), String> {
    postgres.sql(
        database,
        &format!(
            "INSERT INTO order_lines (id, order_id, product_id, quantity, created_at) \
             SELECT uuidv7(), o.id, p.ids[1 + floor(random() * {PRODUCTS})::int], k, o.created_at \
             FROM orders o, generate_series(1, {LINES}) k, \
             (SELECT array_agg(id) AS ids FROM products) p \
             WHERE NOT EXISTS (SELECT 1 FROM order_lines l WHERE l.order_id = o.id)"
        ),
    )?;
    Ok(())
}

/// The products of the lines, and the lines of each order.
pub const PRODUCTS: u64 = 1000;
pub const LINES: u64 = 5;

/// Adds to the project what the template has not: products, the lines of each order, and
/// the routes that load them with the orders (`project/catalog/`). The orders get the index
/// their list sorts by, so that the list measures Balise rather than a sort of every order
/// of a user.
fn relations(root: &Path) -> Result<(), String> {
    let catalog = root.join("src/catalog");
    fs::create_dir_all(&catalog).map_err(|e| format!("{}: {e}", catalog.display()))?;
    for (name, text) in [
        ("mod.rs", include_str!("../project/catalog/mod.rs")),
        ("model.rs", include_str!("../project/catalog/model.rs")),
    ] {
        fs::write(catalog.join(name), text).map_err(|e| e.to_string())?;
    }
    let edit = |file: &str, from: &str, to: &str| -> Result<(), String> {
        let path = root.join(file);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !text.contains(from) {
            return Err(format!("{file}: no `{}` to change", from.trim()));
        }
        fs::write(&path, text.replacen(from, to, 1)).map_err(|e| e.to_string())
    };
    edit("src/main.rs", "mod auth;\n", "mod auth;\nmod catalog;\n")?;
    edit(
        "src/orders/model.rs",
        "#[model(owned_by = User)]\n",
        "#[model(owned_by = User)]\n#[index(user, created_at, id)]\n",
    )?;
    edit(
        "src/orders/model.rs",
        "    pub updated_at: DateTime,\n",
        "    pub updated_at: DateTime,\n    pub lines: HasMany<crate::catalog::model::OrderLine>,\n",
    )
}

/// The production binary, running on its cores, stopped when dropped.
pub struct App {
    child: Child,
}

impl App {
    pub fn start(project: &Project, url: &str, folder: &Path) -> Result<App, String> {
        // What an interrupted run left would answer in its place.
        if answers(APP_PORT) {
            return Err(format!(
                "port {APP_PORT} is taken: an app of a stopped run?"
            ));
        }
        fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let log = fs::File::create(folder.join("app.log")).map_err(|e| e.to_string())?;
        let child = Command::new("taskset")
            .args(["-c", APP_CPUS])
            .arg(&project.binary)
            .current_dir(folder)
            .env("DATABASE_URL", url)
            .env("BALISE_PORT", APP_PORT.to_string())
            .env("BALISE_APP_URL", format!("http://localhost:{APP_PORT}"))
            .env("BALISE_MAIL_FROM", "bench <bench@example.com>")
            .env("SMTP_URL", "smtp://127.0.0.1:2525")
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|e| format!("{}: {e}", project.binary.display()))?;
        let mut app = App { child };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !answers(APP_PORT) {
            if Instant::now() > deadline || app.child.try_wait().ok().flatten().is_some() {
                let log = fs::read_to_string(folder.join("app.log")).unwrap_or_default();
                return Err(format!("the app does not start:\n{log}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(app)
    }

    /// The most memory the app held, in MB: its peak resident set.
    pub fn peak_memory(&self) -> f64 {
        let status =
            fs::read_to_string(format!("/proc/{}/status", self.child.id())).unwrap_or_default();
        status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|kb| kb.trim().trim_end_matches("kB").trim().parse::<f64>().ok())
            .map_or(0.0, |kb| kb / 1024.0)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-INT", &self.child.id().to_string()])
            .status();
        let _ = self.child.wait();
    }
}

/// Moves this process to the load's cores: the threads it starts after follow.
pub fn pin_load() -> Result<(), String> {
    run_ok(Command::new("taskset").args(["-cp", LOAD_CPUS, &std::process::id().to_string()]))
}

fn answers(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let request = "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut head = [0u8; 12];
    stream.read_exact(&mut head).is_ok() && head.ends_with(b"200")
}

fn balise(cli: &Path, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<(), String> {
    run_ok(
        Command::new(cli)
            .args(args)
            .current_dir(dir)
            .envs(env.iter().copied()),
    )
}

fn run_ok(command: &mut Command) -> Result<(), String> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{:?}: {e}", command.get_program()))?;
    match out.status.success() {
        true => Ok(()),
        false => Err(format!(
            "{:?} {:?} failed:\n{}{}",
            command.get_program(),
            command.get_args().collect::<Vec<_>>(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )),
    }
}
