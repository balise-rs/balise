use balise::prelude::*;

#[derive(CommandArgs)]
struct Tuple(String);

#[derive(CommandArgs)]
struct OptionalFlag {
    force: Option<bool>,
}

#[derive(CommandArgs)]
struct Help {
    help: String,
}

#[derive(CommandArgs)]
struct NotTyped {
    file: std::fs::File,
    limit: Option<Vec<String>>,
}

fn main() {}
