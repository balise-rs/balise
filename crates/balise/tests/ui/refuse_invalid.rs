use balise::prelude::*;

#[derive(Input)]
struct NoMessage {
    #[input(refuse(ends_with("@gmail.com")))]
    contact: String,
}

#[derive(Input)]
struct NoValue {
    #[input(refuse(contains(), message = "is refused"))]
    contact: String,
}

#[derive(Input)]
struct UnknownMatcher {
    #[input(refuse(matches("a"), message = "is refused"))]
    contact: String,
}

#[derive(Input)]
struct NotText {
    #[input(refuse(equals("1"), message = "is refused"))]
    quantity: u32,
}

#[derive(Input)]
struct DefaultRefused {
    #[input(refuse(equals("root"), message = "is reserved"), default = "Root")]
    login: String,
}

fn main() {}
