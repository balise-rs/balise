//! `balise migrate`: writes the draft migration from the models, with the decisions a diff
//! cannot make (`--rename`, `--drop`). `balise migrate freeze` makes the draft the next
//! migration. Never a question: what is ambiguous fails with the options to give.

use balise_core::error_codes::{CLI0002, CLI0004, CLI0005, DB0002, DB0007, DB0008};
use balise_core::json::Value;
use balise_orm::diff::Decision;

use crate::args::{Arg, Opt, Parsed};
use crate::migrations::{self, Rewrite};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "migrate",
    summary: "Write the draft migration from the models (`balise dev` does it after each build), and `balise migrate freeze` to make it the next migration.",
    arguments: "[freeze]",
    options: &[
        Opt::value(
            "--rename",
            "old=new",
            &[],
            "a table or column of the last migration renamed in the models: `orders.contact=email`",
        ),
        Opt::value(
            "--drop",
            "name",
            &[],
            "a table or column of the last migration dropped with its data: `orders.contact`",
        ),
        Opt::flag(
            "--sql",
            "add a part to the draft for SQL written by hand: a backfill of rows, what the models cannot express",
        ),
        Opt::flag(
            "--breaking",
            "with `freeze`: changes that break the running version, a deploy with downtime",
        ),
    ],
    for_agents: true,
    tool: Some(&[Arg::one_of(
        "action",
        &["freeze"],
        false,
        "`freeze` to make the draft the next migration; left out, write the draft",
    )]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let freeze = match parsed.positionals.as_slice() {
        [] => false,
        [one] if one == "freeze" => true,
        [other, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", other),
                    ("option", "balise migrate"),
                    ("expected", "`freeze`, or nothing"),
                ],
                &[],
            ));
        }
    };
    if freeze {
        if let Some(option) = ["--rename", "--drop", "--sql"]
            .into_iter()
            .find(|option| parsed.given(option))
        {
            return Err(Failure::usage(
                CLI0005,
                &[("first", "freeze"), ("second", option)],
                &[],
            ));
        }
    } else if parsed.has("--breaking") {
        return Err(Failure::usage(
            CLI0002,
            &[
                ("option", "--breaking"),
                ("command", "migrate"),
                ("suggestion", "; it goes with `balise migrate freeze`"),
            ],
            &[("command", "migrate freeze")],
        ));
    }
    let mut decisions = Vec::new();
    for (option, value) in &parsed.values {
        let Some(decision) = Decision::parse(option, value) else {
            let expected = match *option {
                "--rename" => "`table.column=new_name`, or `table=new_name` for a table",
                _ => "`table.column`, or `table` for a table",
            };
            return Err(Failure::usage(
                CLI0004,
                &[("value", value), ("option", option), ("expected", expected)],
                &[],
            ));
        };
        decisions.push(decision);
    }

    let command = if freeze { "migrate freeze" } else { "migrate" };
    let root = project::require(&context.cwd, command)?;
    if !project::has_orm(&root) {
        return Err(Failure::problem(DB0002, &[("command", command)], &[]));
    }
    let answer = app::ask(context, &root, command, &["schema"])?;
    let models = migrations::models(&answer.json(command)?)?;
    let found = migrations::read(&root)?;
    let rewrite = migrations::rewrite(&found, models, &decisions, parsed.has("--sql"))?;
    migrations::write_draft(&root, &found, &rewrite)?;
    let p = Painter(context.color);
    // Nothing to freeze without a draft.
    if !freeze || rewrite.text.is_none() {
        return Ok(report(&rewrite, None, found.frozen.is_empty(), p));
    }
    let left = migrations::unwritten(&rewrite);
    if !left.is_empty() {
        return Err(unwritten("The draft migration", &left));
    }
    let breaking: Vec<String> = rewrite
        .changes
        .iter()
        .filter(|change| change.breaking())
        .map(|change| change.summary())
        .collect();
    if !breaking.is_empty() && !parsed.has("--breaking") {
        return Err(Failure::problem(
            DB0008,
            &[("changes", &breaking.join("; "))],
            &[],
        ));
    }
    // Rehearsed on rows first, once a frozen migration has a database with rows to keep:
    // a constraint that fails stops the freeze.
    let rehearsed = match found.frozen.is_empty() {
        true => Vec::new(),
        false => rehearse(context, &root)?,
    };
    // A fresh read: the draft was just written.
    let found = migrations::read(&root)?;
    let name = migrations::freeze(&root, &found, &rewrite, parsed.has("--breaking"))?;
    let mut report = report(&rewrite, Some(&name), false, p);
    for line in rehearsed {
        report.text.push('\n');
        report.text.push_str(&line);
    }
    // A breaking migration is a decision, whatever runs this command.
    if parsed.has("--breaking") {
        let who = match crate::decisions::who(&root, "breaking_migration") {
            "agent" => format!("decide it with `balise approve migration.{name} --reason \"…\"`"),
            _ => "the user approves it with `balise approve`".to_string(),
        };
        report.text.push_str(&format!(
            "\nA breaking migration is a sensitive decision, pending until it is approved: {who}."
        ));
    }
    Ok(report)
}

/// The draft rehearsed by the app on rows made from the last frozen schema (`DB0047` when a
/// constraint fails): what it says of them.
fn rehearse(context: &mut Context, root: &std::path::Path) -> Result<Vec<String>, Failure> {
    let command = "migrate freeze";
    let args = &["rehearse-draft"];
    let in_container = project::uses_postgres(root) && std::env::var_os("DATABASE_URL").is_none();
    // Without Docker nor `DATABASE_URL`, no PostgreSQL to rehearse on.
    if in_container && !context.machine.installed("docker") {
        return Ok(vec![
            "Not rehearsed on rows: PostgreSQL is reached through Docker or `DATABASE_URL`, and neither is there.".to_string(),
        ]);
    }
    if in_container && project::builds_in_a_container(root).is_err() {
        return Ok(vec![
            "Not rehearsed on rows: the dev container cannot build a project that needs the rest of its workspace (DEV0046). Set `DATABASE_URL` to rehearse with this machine's cargo.".to_string(),
        ]);
    }
    let answer = match in_container {
        true => app::ask_in_container(context, root, command, args, true)?,
        false => app::ask(context, root, command, args)?,
    };
    let value = answer.json(command)?;
    let text = |value: &Value, key: &str| {
        crate::value::get(value, key)
            .and_then(crate::commands::routes::as_text)
            .unwrap_or_default()
            .to_string()
    };
    let rows = crate::value::number(&value, "rows");
    let mut lines = vec![match crate::value::get(&value, "stopped") {
        None => format!(
            "Rehearsed on {rows} rows made from the last frozen schema: no constraint fails."
        ),
        Some(stopped) => format!(
            "Rehearsed on {rows} rows made from the last frozen schema, until {}/{}/up.sql:{}, where a made-up value failed: {}. The rows of a deployed database may not look like them: check that this step handles yours.",
            migrations::DIR,
            migrations::DRAFT,
            crate::value::number(stopped, "line"),
            text(stopped, "cause")
        ),
    }];
    for fewer in crate::value::array(&value, "fewer") {
        lines.push(format!(
            "  `{}` holds fewer rows: {}",
            text(fewer, "table"),
            text(fewer, "cause")
        ));
    }
    Ok(lines)
}

/// `DB0007`: what is left to write in a migration.
pub fn unwritten(migration: &str, left: &[String]) -> Failure {
    let count = match left.len() {
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    };
    let file = format!("{}/{}/up.sql", migrations::DIR, migrations::DRAFT);
    Failure::problem(
        DB0007,
        &[
            ("migration", migration),
            ("count", &count),
            ("steps", &left.join(", ")),
        ],
        &[("file", &file)],
    )
}

/// The draft, or the migration just frozen, with its changes and what is left to do.
/// `first`: no migration is frozen yet, and the draft creates every table.
fn report(rewrite: &Rewrite, frozen: Option<&str>, first: bool, p: Painter) -> Report {
    let draft = format!("{}/{}/up.sql", migrations::DIR, migrations::DRAFT);
    let mut lines = Vec::new();
    match (frozen, &rewrite.text) {
        (Some(name), _) => lines.push(format!(
            "Frozen: {}",
            p.bold(&format!("{}/{name}/up.sql", migrations::DIR))
        )),
        (None, Some(_)) => lines.push(format!("Draft migration: {}", p.bold(&draft))),
        (None, None) => lines
            .push("The models are those of the last migration: no draft migration.".to_string()),
    }
    let width = rewrite
        .changes
        .iter()
        .map(|change| change.summary().chars().count())
        .max()
        .unwrap_or(0);
    for change in &rewrite.changes {
        let summary = change.summary();
        match change.breaking() {
            true => lines.push(format!("  {summary:<width$}  {}", p.warn("breaking"))),
            false => lines.push(format!("  {summary}")),
        }
    }
    let left = migrations::unwritten(rewrite);
    if frozen.is_none() && !left.is_empty() {
        lines.push(format!(
            "To write: {}, under the `-- write:` lines of {draft}",
            left.join(", ")
        ));
    }
    for column in &rewrite.lost {
        lines.push(format!(
            "Not kept: the data step written for `{column}`, which the models no longer need"
        ));
    }
    for decision in &rewrite.stale {
        lines.push(format!(
            "Left out: `{}`, which matches no change anymore",
            decision.option()
        ));
    }
    if frozen.is_none() && rewrite.text.is_some() {
        if first {
            lines.push("Nothing is frozen yet: the draft creates every table, and no database outside dev has rows to keep. To keep those of a deployed database, freeze what it has before a change: balise migrate freeze".to_string());
        }
        lines.push("Freeze it once the change is done: balise migrate freeze".to_string());
    }

    let texts = |items: Vec<String>| Value::Array(items.into_iter().map(Value::Text).collect());
    let changes = rewrite
        .changes
        .iter()
        .map(|change| {
            Value::Object(vec![
                ("breaking".into(), Value::Bool(change.breaking())),
                ("change".into(), Value::Text(change.summary())),
            ])
        })
        .collect();
    let path = |text: Option<String>| text.map_or(Value::Null, Value::Text);
    Report {
        text: lines.join("\n"),
        data: Value::Object(vec![
            ("changes".into(), Value::Array(changes)),
            (
                "draft".into(),
                path((frozen.is_none() && rewrite.text.is_some()).then(|| draft.clone())),
            ),
            (
                "frozen".into(),
                path(frozen.map(|name| format!("{}/{name}/up.sql", migrations::DIR))),
            ),
            (
                "left_out".into(),
                texts(rewrite.stale.iter().map(Decision::option).collect()),
            ),
            ("not_kept".into(), texts(rewrite.lost.clone())),
            ("to_write".into(), texts(left)),
        ]),
        exit: 0,
    }
}
