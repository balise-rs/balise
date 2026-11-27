//! `balise approve`: the sensitive decisions pending, approved by whom `.balise/policy.toml`
//! says. Without an id, it lists them; in a terminal, the user approves each one. An agent
//! approves one with a reason, `balise approve <id> --agent --reason "…"`, or the `approve`
//! tool, when the policy gives its type to the agent.

use std::path::Path;

use balise_core::error_codes::{CLI0021, CLI0022};
use balise_core::json::{Number, Value};

use crate::args::{Arg, Opt, Parsed};
use crate::decisions::{self, Approval, Pending};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, app, ask, missing, project};

pub const COMMAND: Command = Command {
    name: "approve",
    summary: "Approve the sensitive decisions pending (a budget raised, a breaking migration, a finding accepted, an escape hatch, a new dependency): without an id, list them; the user approves in a terminal, an agent with `--agent --reason` when the policy lets it.",
    arguments: "[<id>]",
    options: &[
        Opt::flag(
            "--agent",
            "approve as the agent, for a type the policy gives to it; outside a terminal, always",
        )
        .cli_only(),
        Opt::value(
            "--reason",
            "text",
            &[],
            "why the decision is right, recorded with it; required from an agent",
        ),
        Opt::flag(
            "--all",
            "in a terminal: approve every pending decision at once",
        )
        .cli_only(),
    ],
    for_agents: true,
    tool: Some(&[Arg::required(
        "id",
        "the pending decision, as `balise approve` lists it: `orders::list.queries`",
    )]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "approve")?;
    let pending = pending(context, &root)?;
    // Outside a terminal, nobody can be asked: it is the agent.
    let agent = parsed.has("--agent") || !context.interactive;
    let p = Painter(context.color);
    match parsed.positionals.first() {
        Some(id) => {
            let Some(decision) = pending.iter().find(|d| d.id == *id) else {
                return Err(Failure::problem(CLI0022, &[("id", id)], &[]));
            };
            let approval = match agent {
                true => as_agent(&root, decision, parsed.value("--reason"))?,
                false => as_human(context, decision, parsed.value("--reason")),
            };
            save(&root, &[approval], p)
        }
        None if pending.is_empty() => Ok(Report {
            text: "No decision pending.".into(),
            data: listed(&root, &pending),
            exit: 0,
        }),
        None if agent => Ok(list(&root, &pending, p)),
        None => {
            let mut approved = Vec::new();
            let all = parsed.has("--all")
                && ask::confirm(
                    context,
                    &format!("Approve the {} decisions pending?", pending.len()),
                    false,
                );
            for decision in &pending {
                let _ = writeln!(
                    context.output,
                    "{}\n  {}",
                    p.bold(&decision.id),
                    describe(decision)
                );
                if all || ask::confirm(context, "Approve it?", false) {
                    approved.push(as_human(context, decision, parsed.value("--reason")));
                }
            }
            save(&root, &approved, p)
        }
    }
}

/// The decisions pending: the budgets read from the routes the app gives, the findings
/// accepted from the code, against the sizes of its schema.
fn pending(context: &mut Context, root: &Path) -> Result<Vec<Pending>, Failure> {
    let routes = app::ask(context, root, "approve", &["routes"])?.json("approve")?;
    let accepted = match project::has_orm(root) {
        true => {
            let schema = app::ask(context, root, "approve", &["schema"])?.json("approve")?;
            let schema = crate::check::queries::Schema::read(&schema);
            crate::check::queries::check(root, Some(&schema)).accepted
        }
        false => Vec::new(),
    };
    Ok(decisions::pending(root, Some(&routes), &accepted))
}

fn as_agent(root: &Path, decision: &Pending, reason: Option<&str>) -> Result<Approval, Failure> {
    if decisions::who(root, decision.kind) != "agent" {
        return Err(Failure::problem(
            CLI0021,
            &[("kind", decision.kind), ("id", &decision.id)],
            &[],
        ));
    }
    let Some(reason) = reason.filter(|reason| !reason.trim().is_empty()) else {
        return Err(missing(
            "approve",
            "`--reason`, why the decision is right",
            &format!(
                "balise approve {} --agent --reason \"the export reads every shop\"",
                decision.id
            ),
        ));
    };
    Ok(approval(decision, reason, "agent".into()))
}

fn as_human(context: &mut Context, decision: &Pending, reason: Option<&str>) -> Approval {
    let reason = match reason {
        Some(reason) => reason.to_string(),
        None => {
            ask::line(context, "Why? (recorded with it; empty to leave it out)").unwrap_or_default()
        }
    };
    let name = context
        .machine
        .output("git", &["config", "user.name"], &context.cwd, &[])
        .ok()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "user".into());
    approval(decision, &reason, format!("human:{name}"))
}

fn approval(decision: &Pending, reason: &str, author: String) -> Approval {
    Approval {
        id: decision.id.clone(),
        kind: decision.kind.to_string(),
        value: decision.value,
        reason: reason.trim().to_string(),
        author,
        date: decisions::today(),
    }
}

fn save(root: &Path, approved: &[Approval], p: Painter) -> Result<Report, Failure> {
    for approval in approved {
        decisions::record(root, approval).map_err(|error| {
            Failure::problem(
                balise_core::error_codes::CLI0012,
                &[
                    ("path", &root.join(decisions::FILE).display().to_string()),
                    ("cause", &error.to_string()),
                ],
                &[],
            )
        })?;
    }
    let text = match approved {
        [] => "Nothing approved.".to_string(),
        approved => approved
            .iter()
            .map(|a| {
                format!(
                    "{} approved, recorded in {}.",
                    p.bold(&a.id),
                    decisions::FILE
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    Ok(Report {
        text,
        data: Value::Array(approved.iter().map(to_value).collect()),
        exit: 0,
    })
}

/// The pending decisions, with who approves each and how.
fn list(root: &Path, pending: &[Pending], p: Painter) -> Report {
    let mut lines = Vec::new();
    for decision in pending {
        let how = match decisions::who(root, decision.kind) {
            "agent" => format!(
                "the agent decides: `balise approve {} --reason \"…\"`, or change the code",
                decision.id
            ),
            _ => "the user decides: they run `balise approve` in a terminal".to_string(),
        };
        lines.push(format!(
            "{}  {}\n  {}",
            p.bold(&decision.id),
            describe(decision),
            p.dim(&how)
        ));
    }
    Report {
        text: lines.join("\n"),
        data: listed(root, pending),
        exit: 0,
    }
}

/// `` `queries` of `orders::list` raised to 14, above its default of 10 (budgets.toml:4) ``.
fn describe(decision: &Pending) -> String {
    format!("{} ({})", decision.what, decision.location)
}

fn listed(root: &Path, pending: &[Pending]) -> Value {
    Value::Array(
        pending
            .iter()
            .map(|decision| {
                Value::Object(vec![
                    ("id".into(), Value::String(decision.id.clone())),
                    ("type".into(), Value::String(decision.kind.into())),
                    ("what".into(), Value::String(decision.what.clone())),
                    ("location".into(), Value::String(decision.location.clone())),
                    (
                        "decides".into(),
                        Value::String(decisions::who(root, decision.kind).into()),
                    ),
                ])
            })
            .collect(),
    )
}

pub fn to_value(approval: &Approval) -> Value {
    Value::Object(vec![
        ("id".into(), Value::String(approval.id.clone())),
        ("type".into(), Value::String(approval.kind.clone())),
        (
            "value".into(),
            Value::Number(Number::Unsigned(approval.value)),
        ),
        ("reason".into(), Value::String(approval.reason.clone())),
        ("author".into(), Value::String(approval.author.clone())),
        ("date".into(), Value::String(approval.date.clone())),
    ])
}
