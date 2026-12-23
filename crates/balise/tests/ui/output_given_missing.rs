use balise::prelude::*;

#[derive(Output)]
#[output(from = Source)]
struct View {
    id: String,
    #[output(given)]
    next_visit: Option<String>,
}

struct Source {
    id: String,
}

fn main() {
    let _ = View::from(Source { id: String::new() });
    let _: View = Source { id: String::new() }.into();
}
