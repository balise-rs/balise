//! Benchmark of the durations Balise's users wait for: generates the reference project, then
//! measures its compilations (`measure`) and the commands themselves (`commands`).

mod commands;
mod generate;
mod measure;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("generate") => generate::main(args),
        Some("measure") => measure::main(args),
        Some("commands") => commands::main(args),
        _ => Err(format!(
            "usage:\n  {}\n  {}\n  {}",
            generate::USAGE,
            measure::USAGE,
            commands::USAGE
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("compile-bench: {message}");
            ExitCode::FAILURE
        }
    }
}
