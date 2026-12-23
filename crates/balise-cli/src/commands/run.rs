//! `balise run <name> [arguments]`: a command of the app, `#[balise::command]`, on the dev
//! database, as `./app <name>` runs it in production.

use std::io::IsTerminal;

use balise_core::json::{Number, Value};

use crate::app::{self, Link};
use crate::args::{Arg, Parsed};
use crate::{Command, Context, Failure, Report, project};

pub const COMMAND: Command = Command {
    name: "run",
    summary: "Run a command of the app, `#[balise::command]`, or of its accounts, `user create`, on the dev database: the app is built, then run from the project's root, in the dev container on PostgreSQL. Everything after the name is the command's, as given to `./app <name>` in production; without a name, the commands are listed. Its exit code is this command's. As a tool it answers `exit_code`, `stdout` and `stderr`, and cannot answer a question of the command.",
    arguments: "[<name> [<arguments>]]",
    options: &[],
    for_agents: true,
    tool: Some(&[
        Arg::optional(
            "name",
            "the command: `import-prices`; left out, the commands are listed",
        ),
        Arg::list(
            "arguments",
            "what follows the name, one word an item: `[\"prices.csv\", \"--dry-run\"]`",
        ),
    ]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let root = project::require(&context.cwd, "run")?;
    let mut args: Vec<&str> = parsed.positionals.iter().map(String::as_str).collect();
    if args.is_empty() {
        args.push("--help");
    }
    let stdio = match context.passthrough && !parsed.has("--json") {
        true => Link::Passed {
            terminal: std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
                && std::io::stderr().is_terminal(),
        },
        false => Link::Kept,
    };
    let output = app::run_command(context, &root, &args, stdio)?;
    // Ended by a signal, without a code of its own: as a shell says it of Ctrl-C.
    let code = output.status.code().unwrap_or(130);
    let exit = u8::try_from(code).unwrap_or(1);
    let data = |stdout: String, stderr: String| {
        Value::Object(vec![
            (
                "exit_code".into(),
                Value::Number(Number::Integer(code.into())),
            ),
            ("stdout".into(), Value::Text(stdout)),
            ("stderr".into(), Value::Text(stderr)),
        ])
    };
    let text = match stdio {
        // Already written.
        Link::Passed { .. } => String::new(),
        Link::Kept => {
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            let mut text = format!("exit_code: {code}");
            for (name, written) in [("stdout", &stdout), ("stderr", &stderr)] {
                if !written.is_empty() {
                    text.push_str(&format!("\n{name}:\n{}", written.trim_end()));
                }
            }
            return Ok(Report {
                text,
                data: data(stdout, stderr),
                exit,
            });
        }
    };
    Ok(Report {
        text,
        data: data(String::new(), String::new()),
        exit,
    })
}
