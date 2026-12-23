use balise::prelude::*;

#[derive(Output)]
struct NoModel {
    #[output(given)]
    next_visit: Option<String>,
}

#[derive(Output)]
#[output(from = Source)]
struct Both {
    #[output(from = |row| row.id.clone(), given)]
    id: String,
}

#[derive(Output)]
#[output(from = Source)]
struct Placeholder {
    #[output(from = |_| None)]
    next_visit: Option<String>,
}

struct Source {
    id: String,
}

fn main() {}
