//! `balise approvals`: the sensitive decisions taken, from `.balise/approvals.toml`, to review
//! them afterwards: `--by agent`, `--since 2026-10-01`.

use balise_core::error_codes::CLI0004;
use balise_core::json::Value;

use crate::args::{Opt, Parsed};
use crate::decisions;
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, project};

pub const COMMAND: Command = Command {
    name: "approvals",
    summary: "List the sensitive decisions taken, with who took them, when and why: `--by agent` to review the agent's.",
    arguments: "",
    options: &[
        Opt::value(
            "--by",
            "who",
            &["agent", "human"],
            "the decisions of the agent, or of a person",
        ),
        Opt::value(
            "--since",
            "date",
            &[],
            "the decisions taken on this day or after: `2026-10-01`",
        ),
    ],
    for_agents: true,
    tool: Some(&[]),
    exclusive: &[],
    writes: false,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "approvals")?;
    let since = parsed.value("--since");
    if let Some(since) = since
        && !is_date(since)
    {
        return Err(Failure::usage(
            CLI0004,
            &[
                ("value", since),
                ("option", "--since"),
                ("expected", "a day, `2026-10-01`"),
            ],
            &[],
        ));
    }
    let by = parsed.value("--by");
    let approvals: Vec<decisions::Approval> = decisions::approvals(&root)
        .into_iter()
        .filter(|a| match by {
            Some("agent") => a.author == "agent",
            Some(_) => a.author.starts_with("human"),
            None => true,
        })
        .filter(|a| since.is_none_or(|since| a.date.as_str() >= since))
        .collect();
    let p = Painter(context.color);
    let text = match approvals.is_empty() {
        true => "No decision recorded.".to_string(),
        false => approvals
            .iter()
            .map(|a| {
                let reason = match a.reason.is_empty() {
                    true => String::new(),
                    false => format!("\n  {}", a.reason),
                };
                format!(
                    "{}  {}  {} · {}{reason}",
                    a.date,
                    p.bold(&a.id),
                    a.kind,
                    a.author
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    Ok(Report {
        text,
        data: Value::Array(approvals.iter().map(super::approve::to_value).collect()),
        exit: 0,
    })
}

/// `2026-10-01`.
fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        })
}
