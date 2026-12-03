use balise::prelude::*;

#[derive(Output)]
struct View {
    #[output(from = |row| row.id.is_empty())]
    empty: bool,
}

#[derive(Output)]
#[output(from = Source)]
struct Other {
    #[output(with = 1)]
    id: String,
}

struct Source {
    id: String,
}

fn main() {}
