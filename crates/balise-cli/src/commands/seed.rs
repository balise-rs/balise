//! `balise seed dev`: empties the dev database, then loads a dataset of `src/seeds/`, written
//! with the factories. The app loads it itself, in its dev build, as it connects when it
//! starts.

use balise_core::error_codes::{CLI0003, CLI0004, DB0002};

use crate::args::{Arg, Parsed};
use crate::style::Painter;
use crate::{Command, Context, Failure, Report, app, project};

pub const COMMAND: Command = Command {
    name: "seed",
    summary: "Empty the dev database and load a dataset of `src/seeds/`: `balise seed dev`. `balise dev` loads `dev` in a new database.",
    arguments: "<name>",
    options: &[],
    for_agents: true,
    tool: Some(&[Arg::required("name", "the dataset of `src/seeds/`: `dev`")]),
    exclusive: &[],
    writes: true,
    run,
};

fn run(parsed: &Parsed, context: &mut Context) -> Result<Report, Failure> {
    let name = match parsed.positionals.as_slice() {
        [name] => name.as_str(),
        [] => {
            return Err(Failure::usage(
                CLI0003,
                &[("command", "seed"), ("missing", "the name of the dataset")],
                &[("example", "balise seed dev")],
            ));
        }
        [_, extra, ..] => {
            return Err(Failure::usage(
                CLI0004,
                &[
                    ("value", extra),
                    ("option", "balise seed"),
                    ("expected", "one dataset"),
                ],
                &[],
            ));
        }
    };
    let root = project::require(&context.cwd, "seed")?;
    if !project::has_orm(&root) {
        return Err(Failure::problem(DB0002, &[("command", "seed")], &[]));
    }
    // Decided once: the guard, the run and its note cannot disagree.
    let here = app::runs_here(&root, context.machine);
    if here && project::uses_postgres(&root) {
        // Before anything is built, migrated or written.
        app::empties_this_machine_only(&root)?;
    }
    let answer = app::ask_with_database(context, &root, "seed", &["seed", name], here)?;
    let value = answer.json("seed")?;
    let p = Painter(context.color);
    let mut text = p.success(&format!(
        "The dev database holds the dataset `{name}`, and nothing else"
    ));
    if let Some(note) = answer.note {
        text.push_str(&format!("\nnote: {note}"));
    }
    Ok(Report::new(text, value))
}
