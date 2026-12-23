//! `balise audit`: the project's tests are its scenarios. They run with the instrumentation
//! of dev (the `dev` feature), each writing in a journal of the run what its requests did:
//! the queries, the size of the response, the time, and the findings of the instrumentation
//! (see `balise_core::journal`). With `--scale`, they run again on a template whose tables
//! are filled, and the two runs are compared.

pub mod escapes;
pub mod report;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

use balise_core::error_codes::{CLI0013, DEV0010, DEV0020};
use balise_core::journal::{AUDIT, AUDIT_SCALE};
use balise_core::json::{self, Value};

use crate::dev::docker::Compose;
use crate::value::{array, get, number, text};
use crate::{Context, Failure, app, project};

/// Where the runs write, in the project.
pub const DIR: &str = ".balise/dev/audit";
/// The last report, which the next one is compared with.
pub const LAST: &str = ".balise/dev/audit/last.json";
/// The rules of each input as the last audit that knew them saw them.
pub const RULES: &str = ".balise/dev/audit/rules.json";

/// How a test ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestRun {
    pub name: String,
    pub passed: bool,
    /// The first line of its failure.
    pub failure: Option<String>,
}

/// What a request of a test measured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub test: String,
    pub handler: String,
    /// Where its handler is: `src/orders/mod.rs:12`.
    pub location: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub duration_us: u64,
    /// When the `orm` module counts them.
    pub queries: Option<u64>,
    pub query_budget: u64,
    pub response_size: u64,
    pub response_budget: u64,
}

/// A finding of the instrumentation, for a request of a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub test: String,
    pub code: String,
    /// `warn` or `info`.
    pub level: String,
    pub message: String,
    pub fix: String,
    pub location: String,
    pub handler: String,
    /// The time its queries took, when it counts them.
    pub total_ms: u64,
    /// Its safe fix: the index a full scan needs.
    pub edit: Option<crate::fix::Edit>,
}

/// What a table of the template got, at scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    pub table: String,
    pub rows: u64,
    pub declared: Option<u64>,
    pub target: u64,
    /// Why it got no rows.
    pub error: Option<String>,
}

/// What a test run wrote.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Run {
    pub tests: Vec<TestRun>,
    /// The tests cargo ran that the audit does not see: plain `#[test]`s.
    pub unaudited: usize,
    pub requests: Vec<Request>,
    pub findings: Vec<Finding>,
    pub fills: Vec<Fill>,
}

impl Run {
    /// Reads the journal of a run, one JSON record per line.
    pub fn read(content: &str) -> Run {
        let mut run = Run::default();
        for line in content.lines() {
            let Ok(record) = json::parse(line.as_bytes()) else {
                continue;
            };
            let field = |key: &str| text(&record, key).unwrap_or_default().to_string();
            let count = |key: &str| number(&record, key) as u64;
            match text(&record, "kind").unwrap_or_default() {
                "test" => run.tests.push(TestRun {
                    name: field("name"),
                    passed: matches!(get(&record, "passed"), Some(Value::Bool(true))),
                    failure: text(&record, "failure").map(str::to_string),
                }),
                "request" => run.requests.push(Request {
                    test: field("test"),
                    handler: field("handler"),
                    location: field("location"),
                    method: field("method"),
                    path: field("path"),
                    status: count("status") as u16,
                    duration_us: count("duration_us"),
                    queries: get(&record, "queries").map(|_| count("queries")),
                    query_budget: count("query_budget"),
                    response_size: count("response_size"),
                    response_budget: count("response_budget"),
                }),
                // Each test binary says what the template holds: once is enough.
                "fill"
                    if run
                        .fills
                        .iter()
                        .any(|f| Some(f.table.as_str()) == text(&record, "table")) => {}
                "fill" => run.fills.push(Fill {
                    table: field("table"),
                    rows: count("rows"),
                    declared: get(&record, "declared").map(|_| count("declared")),
                    target: count("target"),
                    error: text(&record, "error").map(str::to_string),
                }),
                "event" => {
                    let Some(event) = get(&record, "event") else {
                        continue;
                    };
                    let test = field("test");
                    let field = |key: &str| text(event, key).unwrap_or_default().to_string();
                    if !field("code").starts_with("PERF") {
                        continue;
                    }
                    run.findings.push(Finding {
                        test,
                        code: field("code"),
                        level: field("level"),
                        message: field("message"),
                        fix: field("fix"),
                        location: field("location"),
                        handler: field("handler"),
                        total_ms: number(event, "total_ms") as u64,
                        edit: get(event, "index").and_then(crate::fix::Edit::from_value),
                    });
                }
                _ => {}
            }
        }
        run
    }

    /// The tests that failed, with their failure.
    pub fn failed(&self) -> impl Iterator<Item = &TestRun> {
        self.tests.iter().filter(|test| !test.passed)
    }
}

/// Runs the tests of the project at `root` for an audit: on this machine with its Rust and
/// SQLite, in the dev container otherwise, as `balise test`. With `scale`, on a template
/// filled with that many rows in each table that declares no size.
pub fn run(root: &Path, context: &mut Context, scale: Option<u64>) -> Result<Run, Failure> {
    run_tests(root, context, scale, &[])
}

/// As [`run`], with only the tests `only` names when it is not empty, one at a time: the
/// run that tells whether a finding of timing comes from the code or from the load.
pub fn run_tests(
    root: &Path,
    context: &mut Context,
    scale: Option<u64>,
    only: &[String],
) -> Result<Run, Failure> {
    let name = match scale {
        Some(_) => "scale.jsonl",
        None => "tests.jsonl",
    };
    let file = format!("{DIR}/{name}");
    let _ = std::fs::create_dir_all(root.join(DIR));
    let _ = std::fs::remove_file(root.join(&file));
    let scale = scale.map(|rows| rows.to_string()).unwrap_or_default();
    let seed = seed_from(std::env::var(SEED).ok());
    let mut args = vec!["test", "--features", "dev", "--no-fail-fast"];
    if !only.is_empty() {
        args.extend(["--", "--test-threads=1", "--exact"]);
        args.extend(only.iter().map(String::as_str));
    }
    let postgres = project::uses_postgres(root);
    let output = match app::runs_here(root, context.machine) {
        true => {
            let output = Command::new("cargo")
                .args(args)
                .env(AUDIT, &file)
                .env(AUDIT_SCALE, &scale)
                .env(SEED, &seed)
                .current_dir(root)
                .stdin(Stdio::null())
                .output()
                .map_err(|error| {
                    Failure::problem(
                        DEV0010,
                        &[("command", "test"), ("cause", &error.to_string())],
                        &[],
                    )
                })?;
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            match output.status.success() {
                true => Ok(stdout),
                false => Err((stdout, String::from_utf8_lossy(&output.stderr).into_owned())),
            }
        }
        false => {
            if !context.machine.installed("docker") {
                return Err(Failure::problem(CLI0013, &[("command", "audit")], &[]));
            }
            let compose = Compose::new(root, context.machine, false)?;
            if postgres {
                compose.database_up(context.machine)?;
            }
            let running = compose.running(context.machine)?;
            let script = format!(
                r#"audit="$1" scale="$2" seed="$3"; shift 3; exec env {AUDIT}="$audit" {AUDIT_SCALE}="$scale" {SEED}="$seed" cargo test --features dev --no-fail-fast "$@""#
            );
            let mut script_args = vec![file.as_str(), scale.as_str(), seed.as_str()];
            if !only.is_empty() {
                script_args.extend(["--", "--test-threads=1", "--exact"]);
                script_args.extend(only.iter().map(String::as_str));
            }
            compose
                .output_in(running, &script, &script_args)?
                .map_err(|stderr| (String::new(), stderr))
        }
    };
    let records = std::fs::read_to_string(root.join(&file)).unwrap_or_default();
    let mut run = Run::read(&project::local(root, records));
    let stdout = match &output {
        Ok(stdout) | Err((stdout, _)) => stdout,
    };
    run.unaudited = ran(stdout).saturating_sub(run.tests.len());
    // Tests that fail are what the audit reports; tests that do not build stop it.
    if let Err((_, stderr)) = output
        && run.tests.is_empty()
    {
        return Err(Failure::problem(
            DEV0020,
            &[("errors", &errors(&stderr))],
            &[],
        ));
    }
    Ok(run)
}

/// The seed of the fake values the tests draw.
const SEED: &str = "BALISE_SEED";

/// The seed of the fake values of an audit: the caller's, or `1`. An audit compares runs, so
/// its tests draw the same values each time: what it reports changes with the code only.
fn seed_from(given: Option<String>) -> String {
    given
        .filter(|seed| seed.trim().parse::<u64>().is_ok())
        .unwrap_or_else(|| "1".to_string())
}

/// How many tests cargo ran, passed or failed, from its lines
/// `test result: ok. 14 passed; 0 failed; …`.
fn ran(stdout: &str) -> usize {
    stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("test result: "))
        .map(|result| {
            result
                .split([';', '.'])
                .filter_map(|part| {
                    let (count, what) = part.trim().split_once(' ')?;
                    matches!(what, "passed" | "failed").then(|| count.parse::<usize>().ok())?
                })
                .sum::<usize>()
        })
        .sum()
}

/// The first errors of cargo's output, or its last line.
fn errors(stderr: &str) -> String {
    let found: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("error") && !line.starts_with("error: could not compile"))
        .take(3)
        .collect();
    match found.is_empty() {
        true => stderr.lines().last().unwrap_or_default().trim().to_string(),
        false => found.join("; "),
    }
}

/// The rules of each input, by field: `UpdateOrder` → `quantity` → `min: 1, max: 20`.
pub type InputRules = BTreeMap<String, Vec<(String, String)>>;

/// What the app says of the inputs of its routes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteRules {
    /// The rules of every input.
    pub inputs: InputRules,
    /// The inputs each handler takes, the nested ones too.
    pub routes: Vec<(String, Vec<String>)>,
}

impl RouteRules {
    /// What the description of the app says; none when it is only the list of routes.
    pub fn of(description: &Value) -> Option<RouteRules> {
        get(description, "types")?;
        Some(RouteRules {
            inputs: balise_ts::input_rules(description)
                .into_iter()
                .map(|rules| (rules.input, rules.fields))
                .collect(),
            routes: balise_ts::route_inputs(description),
        })
    }

    /// The inputs `handler` takes.
    pub fn inputs_of(&self, handler: &str) -> &[String] {
        self.routes
            .iter()
            .find(|(h, _)| h == handler)
            .map_or(&[], |(_, inputs)| inputs)
    }
}

/// The rules the last audit saw, as it kept them; none when there was no audit before, or
/// its file cannot be read.
pub fn read_rules(root: &Path) -> Option<InputRules> {
    let value = json::parse(&std::fs::read(root.join(RULES)).ok()?).ok()?;
    let Some(Value::Object(inputs)) = get(&value, "inputs") else {
        return None;
    };
    Some(
        inputs
            .iter()
            .map(|(input, fields)| {
                let fields = match fields {
                    Value::Object(fields) => fields
                        .iter()
                        .filter_map(|(field, rules)| {
                            Some((field.clone(), text_of(rules)?.to_string()))
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                (input.clone(), fields)
            })
            .collect(),
    )
}

fn text_of(value: &Value) -> Option<&str> {
    match value {
        Value::Text(text) => Some(text),
        _ => None,
    }
}

/// Keeps the rules of the inputs, for the next audit to compare with.
pub fn write_rules(root: &Path, rules: &InputRules) {
    let inputs = rules
        .iter()
        .map(|(input, fields)| {
            let fields = fields
                .iter()
                .map(|(field, rules)| (field.clone(), Value::Text(rules.clone())))
                .collect();
            (input.clone(), Value::Object(fields))
        })
        .collect();
    let mut out = String::new();
    json::write_value(
        &mut out,
        &Value::Object(vec![("inputs".into(), Value::Object(inputs))]),
    );
    let _ = std::fs::create_dir_all(root.join(DIR));
    let _ = std::fs::write(root.join(RULES), out);
}

/// What the app says of its routes, whose handlers the tests should call: its description,
/// which holds the rules of the inputs too; the list of its routes when it cannot describe
/// itself; none when it cannot say.
pub fn routes(root: &Path, context: &mut Context) -> Option<Value> {
    for command in ["describe", "routes"] {
        if let Ok(answer) = crate::app::ask(context, root, "audit", &[command])
            && let Ok(value) = answer.json("audit")
        {
            return Some(value);
        }
    }
    None
}

/// The handlers of `routes`.
pub fn handlers(routes: &Value) -> Vec<String> {
    array(routes, "routes")
        .iter()
        .filter_map(|route| text(route, "handler"))
        .map(str::to_string)
        .collect()
}

/// A digest of what the tests run: the sources, the manifest and the migrations of the
/// project, then those of the crates it shares with a workspace. Two audits with the same
/// digest ran the same code.
pub fn sources_digest(root: &Path) -> String {
    fn walk(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => walk(&path, files),
                false => files.push(path),
            }
        }
    }
    let mut files = vec![root.join("Cargo.toml")];
    for dir in ["src", "tests", "migrations"] {
        walk(&root.join(dir), &mut files);
    }
    files.sort();
    // FNV-1a: stable from a version of the CLI to the next.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    // After the project's own, so that the digest of a project alone does not move.
    let mut shared: Vec<(std::path::PathBuf, std::path::PathBuf)> =
        project::shared_files(&project::shared_crates(root), true)
            .into_iter()
            .map(|file| (project::shown(root, &file), file))
            .collect();
    shared.sort();
    shared.dedup();
    let own = files.into_iter().map(|file| {
        let relative = file.strip_prefix(root).unwrap_or(&file).to_path_buf();
        (relative, file)
    });
    for (relative, file) in own.chain(shared) {
        let Ok(content) = std::fs::read(&file) else {
            continue;
        };
        feed(relative.to_string_lossy().as_bytes());
        feed(&[0]);
        feed(&content);
        feed(&[0]);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::{
        InputRules, RULES, RouteRules, ran, read_rules, seed_from, sources_digest, write_rules,
    };

    #[test]
    fn the_tests_cargo_ran_are_counted_from_its_results() {
        let stdout = "running 14 tests\n\ntest result: FAILED. 13 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s\n\n   Doc-tests shop\n\ntest result: ok. 0 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        assert_eq!(ran(stdout), 14);
        assert_eq!(ran(""), 0);
    }

    #[test]
    fn an_audit_draws_the_same_fake_values_unless_a_seed_is_given() {
        assert_eq!(seed_from(None), "1");
        assert_eq!(seed_from(Some("425538289".into())), "425538289");
        assert_eq!(seed_from(Some("not a number".into())), "1");
    }

    #[test]
    fn the_rules_kept_are_read_back_and_a_missing_file_says_nothing() {
        let root = std::env::temp_dir().join(format!("balise-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(read_rules(&root), None);
        let rules: InputRules = [(
            "UpdateOrder".to_string(),
            vec![("quantity".to_string(), "min: 1, max: 20".to_string())],
        )]
        .into();
        write_rules(&root, &rules);
        assert_eq!(read_rules(&root), Some(rules));
        std::fs::write(root.join(RULES), "garbage").unwrap();
        assert_eq!(read_rules(&root), None);
        let _ = std::fs::remove_dir_all(&root);
        // A list of routes without types has no rules to compare.
        let routes = balise_core::json::parse(br#"{"routes":[]}"#).unwrap();
        assert_eq!(RouteRules::of(&routes), None);
    }

    #[test]
    fn the_digest_counts_the_shared_crates() {
        use crate::project::workspace_fixture::{create, write};
        let folder = create("digest-workspace");
        let root = folder.join("ws/app");
        let mut last = sources_digest(&root);
        for (file, counts) in [
            ("ws/shared/src/lib.rs", true),
            ("ws/deeper/src/lib.rs", true),
            ("ws/testing/src/lib.rs", true),
            ("away/src/lib.rs", true),
            ("ws/balise/src/lib.rs", false),
        ] {
            write(&folder, file, "// changed");
            let now = sources_digest(&root);
            assert_eq!(now != last, counts, "{file}");
            last = now;
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The constant was computed by the CLI before it followed shared crates: a report
    /// written then stays comparable.
    #[test]
    fn the_digest_of_a_project_alone_does_not_move() {
        use crate::project::workspace_fixture::write;
        let root = std::env::temp_dir().join(format!("balise-digest-{}", std::process::id()));
        for (file, content) in [
            (
                "Cargo.toml",
                "[package]\nname = \"app\"\n\n[dependencies]\nbalise = \"0.1\"\n",
            ),
            ("src/main.rs", "fn main() {}\n"),
            ("src/orders/mod.rs", "// orders\n"),
            ("tests/api.rs", "// api\n"),
            ("migrations/0001_init/up.sql", "CREATE TABLE a ();\n"),
        ] {
            write(&root, file, content);
        }
        assert_eq!(sources_digest(&root), "19038256eac646f1");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
