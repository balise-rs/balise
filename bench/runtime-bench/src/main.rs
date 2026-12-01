//! Benchmark of what the visitors of Balise's users wait for: the response times of a
//! project's routes, alone and under load, and what serving them costs (throughput, memory,
//! statements per request), on the project `balise new` creates, built for production.
//!
//! ```text
//! runtime-bench [--project DIR] [--cli FILE] [--repository DIR] [--rows N,...]
//!               [--only SCENARIO,...] [--runs N] [--rate N] [--baseline FILE] [--out FILE]
//!               [--profile] [--postgres-setting NAME=VALUE]... [--binary FILE] [--latency MS]
//! ```
//!
//! `--profile` says where the time of a request alone goes instead: the app, and each
//! statement in PostgreSQL. `--postgres-setting synchronous_commit=off` takes the disk's
//! flush out of each write, the same for every variant compared. `--latency 0.5` adds 0.5 ms
//! to each round trip between the app and PostgreSQL, as a network does.

mod latency;
mod load;
mod setup;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use load::{Client, Request, Requests};

const USAGE: &str = "runtime-bench [--project DIR] [--cli FILE] [--repository DIR] [--rows N,...] [--only SCENARIO,...] [--runs N] [--rate N] [--baseline FILE] [--out FILE] [--profile] [--postgres-setting NAME=VALUE]... [--binary FILE] [--latency MS]";

const SCENARIOS: &[&str] = &[
    "health",
    "page",
    "asset",
    "order_get",
    "orders_list",
    "order_create",
    "order_update",
    "order_refused",
    "order_lines",
    "orders_lines",
    "orders_products",
];

/// Requests of a scenario measured alone, after as many to warm up.
const ALONE: u64 = 1000;
/// Connections of the load: what a proxy in front of the app keeps open.
const CONNECTIONS: u64 = 32;
const AT_RATE: Duration = Duration::from_secs(5);
const AT_MOST: Duration = Duration::from_secs(3);
/// The orders a scenario reads and updates in turn, created through the API.
const ORDERS: usize = 200;

/// The contact of the orders `order_create` makes, deleted after it: the volume stays the
/// one measured.
const CREATED: &str = "created@example.com";

/// Beyond this, a difference is not noise: two runs of one version differ by less.
const THRESHOLD_PERCENT: f64 = 5.0;

struct Args {
    project: PathBuf,
    cli: PathBuf,
    repository: PathBuf,
    rows: Vec<u64>,
    scenarios: Vec<String>,
    runs: usize,
    rate: u64,
    baseline: Option<PathBuf>,
    out: Option<PathBuf>,
    /// Where the time of a request alone goes, instead of the measures.
    profile: bool,
    /// Settings given to PostgreSQL, `name=value`: for runs to compare with.
    postgres_settings: Vec<String>,
    /// Another server to start in place of the project's binary, on the same database.
    binary: Option<PathBuf>,
    /// Milliseconds added to each round trip to PostgreSQL, as a network adds them.
    latency: Option<f64>,
}

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("runtime-bench: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let repository = std::env::current_dir().map_err(|e| e.to_string())?;
    let mut parsed = Args {
        project: repository.join("target/bench/runtime/web"),
        cli: repository.join("target/release/balise-cli"),
        repository,
        rows: vec![1_000, 100_000],
        scenarios: SCENARIOS.iter().map(|s| s.to_string()).collect(),
        runs: 3,
        rate: 2_000,
        baseline: None,
        out: None,
        profile: false,
        postgres_settings: Vec::new(),
        binary: None,
        latency: None,
    };
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let number = |text: String| text.parse::<u64>().map_err(|_| format!("{text}: a number"));
        match arg.as_str() {
            "--project" => parsed.project = value()?.into(),
            "--cli" => parsed.cli = value()?.into(),
            "--repository" => parsed.repository = value()?.into(),
            "--rows" => {
                parsed.rows = value()?
                    .split(',')
                    .map(|n| number(n.to_string()))
                    .collect::<Result<_, _>>()?
            }
            "--only" => parsed.scenarios = value()?.split(',').map(str::to_string).collect(),
            "--runs" => parsed.runs = number(value()?)?.max(1) as usize,
            "--rate" => parsed.rate = number(value()?)?.max(1),
            "--baseline" => parsed.baseline = Some(value()?.into()),
            "--out" => parsed.out = Some(value()?.into()),
            "--profile" => parsed.profile = true,
            "--postgres-setting" => parsed.postgres_settings.push(value()?),
            "--binary" => parsed.binary = Some(value()?.into()),
            "--latency" => {
                let text = value()?;
                let ms = text
                    .parse::<f64>()
                    .ok()
                    .filter(|ms| *ms > 0.0)
                    .ok_or(format!("{text}: milliseconds, such as 0.5"))?;
                parsed.latency = Some(ms);
            }
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    if let Some(unknown) = parsed
        .scenarios
        .iter()
        .find(|s| !SCENARIOS.contains(&s.as_str()))
    {
        return Err(format!(
            "{unknown}: a scenario among {}",
            SCENARIOS.join(", ")
        ));
    }
    Ok(parsed)
}

fn run(args: Args) -> Result<(), String> {
    let mut project = setup::project(&args.project, &args.cli, &args.repository)?;
    if let Some(binary) = &args.binary {
        project.binary = binary.clone();
    }
    setup::pin_load()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(8)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let postgres = setup::Postgres::start(&args.postgres_settings)?;
    if let Some(ms) = args.latency {
        let port = setup::POSTGRES_PORT.parse().expect("a port");
        latency::start(port, Duration::from_secs_f64(ms / 1000.0))?;
    }
    // Each run's values of each result, then their median.
    let mut runs: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for &rows in &args.rows {
        let volume = volume(rows);
        let database = format!("bench_{volume}");
        let url = postgres.database(&database)?;
        println!("# {rows} orders");
        setup::fill(&project, &postgres, &database, &url, rows)?;
        let folder = args.project.with_file_name(format!("run-{volume}"));
        // The app alone goes through the latency: the dataset is loaded without it.
        let served = match args.latency {
            Some(_) => url.replace(
                &format!(":{}/", setup::POSTGRES_PORT),
                &format!(":{}/", latency::PORT),
            ),
            None => url.clone(),
        };
        let app = setup::App::start(&project, &served, &folder)?;
        let prepared = runtime.block_on(prepare())?;
        setup::lines(&postgres, &database)?;
        postgres.sql(&database, "VACUUM ANALYZE order_lines")?;
        for run in 0..args.runs {
            for scenario in &args.scenarios {
                let requests = requests(scenario, &prepared);
                let client = match scenario.as_str() {
                    "health" | "page" | "asset" => Client {
                        port: setup::APP_PORT,
                        cookie: String::new(),
                    },
                    _ => prepared.client.clone(),
                };
                let name = format!("{scenario}_{volume}");
                if args.profile {
                    let log = folder.join("app.log");
                    runtime.block_on(profile(
                        &name, &client, &requests, &postgres, &database, &log,
                    ))?;
                    continue;
                }
                let measured = runtime
                    .block_on(measure(&client, &requests, &postgres, &database, args.rate))?;
                if scenario == "order_create" {
                    postgres.sql(
                        &database,
                        &format!("DELETE FROM orders WHERE contact = '{CREATED}'"),
                    )?;
                    postgres.sql(&database, "VACUUM ANALYZE orders")?;
                }
                for (metric, value) in measured {
                    runs.entry(format!("{name}_{metric}"))
                        .or_default()
                        .push(value);
                }
                if run == 0 {
                    print!(".");
                    use std::io::Write;
                    let _ = std::io::stdout().flush();
                }
            }
        }
        println!();
        runs.entry(format!("memory_{volume}_mb"))
            .or_default()
            .push(app.peak_memory());
    }
    let mut results = BTreeMap::new();
    if let Ok(commit) = commit(&args.repository) {
        results.insert("commit".to_string(), commit);
    }
    println!("\n{:<40} {:>10}  {:>7}", "result", "median", "spread");
    for (name, mut values) in runs {
        values.sort_by(f64::total_cmp);
        let median = values[values.len() / 2];
        let spread = match median > 0.0 {
            true => (values[values.len() - 1] - values[0]) / median * 100.0,
            false => 0.0,
        };
        println!(
            "{name:<40} {median:>10.3} {:<4} {spread:>5.1} %",
            unit(&name)
        );
        results.insert(name, format!("{median:.3}"));
    }
    if let Some(baseline) = &args.baseline {
        compare(&read_results(baseline)?, &results);
    }
    if let Some(out) = &args.out {
        write_results(out, &results)?;
    }
    Ok(())
}

/// What the scenarios use: a session of the dataset's user, the orders they read, the
/// asset the page loads.
struct Prepared {
    client: Client,
    orders: Arc<Vec<String>>,
    asset: String,
}

async fn prepare() -> Result<Prepared, String> {
    let anonymous = Client {
        port: setup::APP_PORT,
        cookie: String::new(),
    };
    let sign_in = Request {
        method: "POST",
        path: "/api/auth/sign-in".into(),
        body: Some(r#"{"email":"ann@example.com","password":"password"}"#.into()),
        expect: 200,
    };
    let (_, cookie) = load::session(&anonymous, &sign_in).await?;
    let client = Client {
        port: setup::APP_PORT,
        cookie,
    };
    let mut orders = Vec::new();
    for _ in 0..ORDERS {
        let (status, body) = load::once(&client, &create(2, "bench@example.com")).await?;
        if status != 201 {
            return Err(format!("POST /api/orders: {status} {body}"));
        }
        let id = body
            .split("\"id\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .ok_or(format!("no id in {body}"))?;
        orders.push(id.to_string());
    }
    let page = Request {
        method: "GET",
        path: "/".into(),
        body: None,
        expect: 200,
    };
    // A server without the front end, `--binary`, has none: `asset` then fails.
    let (_, index) = load::once(&anonymous, &page).await?;
    let asset = index
        .split("src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap_or("/no-script-in-index.html")
        .to_string();
    Ok(Prepared {
        client,
        orders: Arc::new(orders),
        asset,
    })
}

/// An order to create; the scenario's are deleted after it, under their own contact.
fn create(quantity: u32, contact: &str) -> Request {
    Request {
        method: "POST",
        path: "/api/orders".into(),
        body: Some(format!(
            r#"{{"quantity":{quantity},"unit_price_cents":1500,"contact":"{contact}"}}"#
        )),
        expect: if quantity == 0 { 422 } else { 201 },
    }
}

fn requests(scenario: &str, prepared: &Prepared) -> Requests {
    let orders = prepared.orders.clone();
    let get = |path: String| Request {
        method: "GET",
        path,
        body: None,
        expect: 200,
    };
    match scenario {
        "health" => Arc::new(move |_| get("/health".into())),
        "page" => Arc::new(move |_| get("/".into())),
        "asset" => {
            let asset = prepared.asset.clone();
            Arc::new(move |_| get(asset.clone()))
        }
        "order_get" => {
            Arc::new(move |n| get(format!("/api/orders/{}", orders[n as usize % orders.len()])))
        }
        "orders_list" => Arc::new(move |_| get("/api/orders".into())),
        "order_create" => Arc::new(|_| create(2, CREATED)),
        "order_update" => Arc::new(move |n| Request {
            method: "PATCH",
            path: format!("/api/orders/{}", orders[n as usize % orders.len()]),
            body: Some(format!(r#"{{"quantity":{}}}"#, 1 + n % 9)),
            expect: 200,
        }),
        "order_lines" => Arc::new(move |n| {
            get(format!(
                "/api/bench/orders/{}",
                orders[n as usize % orders.len()]
            ))
        }),
        "orders_lines" => Arc::new(move |_| get("/api/bench/lines".into())),
        "orders_products" => Arc::new(move |_| get("/api/bench/products".into())),
        _ => Arc::new(|_| create(0, CREATED)),
    }
}

/// One scenario: alone, at the rate, at most; and the statements of a request alone.
async fn measure(
    client: &Client,
    requests: &Requests,
    postgres: &setup::Postgres,
    database: &str,
    rate: u64,
) -> Result<Vec<(&'static str, f64)>, String> {
    load::alone(client, requests, ALONE).await?;
    postgres.statements(database)?;
    let mut alone = load::alone(client, requests, ALONE).await?;
    let statements = postgres.statements(database)? as f64 / ALONE as f64;
    let mut loaded = load::at_rate(client, requests, rate, AT_RATE, CONNECTIONS).await?;
    let most = load::at_most(client, requests, AT_MOST, CONNECTIONS).await?;
    let failed = alone.failed + loaded.failed + most.failed;
    if failed > 0 {
        return Err(format!(
            "{failed} requests failed or answered another status"
        ));
    }
    Ok(vec![
        ("alone_p50_ms", alone.percentile(0.5)),
        ("alone_p99_ms", alone.percentile(0.99)),
        ("loaded_p50_ms", loaded.percentile(0.5)),
        ("loaded_p99_ms", loaded.percentile(0.99)),
        ("loaded_p999_ms", loaded.percentile(0.999)),
        ("most_rps", most.per_second()),
        ("statements", statements),
    ])
}

/// Where the time of a request alone goes: what the visitor waits, what the app took from
/// reading the request to its answer, and what PostgreSQL took for each statement.
async fn profile(
    name: &str,
    client: &Client,
    requests: &Requests,
    postgres: &setup::Postgres,
    database: &str,
    log: &Path,
) -> Result<(), String> {
    load::alone(client, requests, ALONE).await?;
    postgres.statements(database)?;
    let before = fs::metadata(log).map_or(0, |m| m.len()) as usize;
    let mut alone = load::alone(client, requests, ALONE).await?;
    let statements = postgres.detail(database)?;
    postgres.statements(database)?;
    let text = fs::read_to_string(log).map_err(|e| e.to_string())?;
    let mut server: Vec<f64> = text
        .get(before..)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"status\":"))
        .filter_map(|line| line.split("\"duration_ms\":").nth(1))
        .filter_map(|rest| rest.split([',', '}']).next()?.parse().ok())
        .collect();
    server.sort_by(f64::total_cmp);
    let server = server.get(server.len() / 2).copied().unwrap_or_default();
    println!(
        "\n{name}: {:.3} ms for the visitor, {server:.3} ms in the app",
        alone.percentile(0.5)
    );
    for (calls, mean, query) in statements {
        println!(
            "  {:>5.2} per request, {mean:>7.4} ms in PostgreSQL  {query}",
            calls as f64 / ALONE as f64
        );
    }
    Ok(())
}

/// `1k`, `100k`: the volume in a result's name.
fn volume(rows: u64) -> String {
    match rows {
        n if n >= 1_000_000 && n % 1_000_000 == 0 => format!("{}m", n / 1_000_000),
        n if n >= 1_000 && n % 1_000 == 0 => format!("{}k", n / 1_000),
        n => n.to_string(),
    }
}

fn unit(name: &str) -> &'static str {
    match name.rsplit('_').next() {
        Some("ms") => "ms",
        Some("rps") => "/s",
        Some("mb") => "MB",
        _ => "",
    }
}

/// Throughput is better higher; durations, memory and statements, lower.
fn compare(baseline: &BTreeMap<String, String>, results: &BTreeMap<String, String>) {
    let unknown = String::from("unknown");
    println!(
        "\nCompared to {}:",
        baseline.get("commit").unwrap_or(&unknown)
    );
    for (name, value) in results {
        let (Some(Ok(before)), Ok(after)) = (
            baseline.get(name).map(|b| b.parse::<f64>()),
            value.parse::<f64>(),
        ) else {
            continue;
        };
        if before <= 0.0 {
            continue;
        }
        let delta = (after - before) / before * 100.0;
        let worse = match unit(name) {
            "/s" => -delta,
            _ => delta,
        };
        let flag = match worse > THRESHOLD_PERCENT {
            true => "  WARNING: worse",
            false => "",
        };
        let unit = unit(name);
        println!(
            "{name:<40} {before:>10.3} {unit:<4} -> {after:>10.3} {unit:<4} {delta:>+6.1} %{flag}"
        );
    }
}

fn read_results(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

fn write_results(out: &Path, results: &BTreeMap<String, String>) -> Result<(), String> {
    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text: String = results.iter().map(|(k, v)| format!("{k} {v}\n")).collect();
    fs::write(out, text).map_err(|e| format!("{}: {e}", out.display()))
}

fn commit(repository: &Path) -> Result<String, String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(repository)
        .output()
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
