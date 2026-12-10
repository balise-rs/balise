use balise::prelude::*;

#[derive(Input)]
struct DuplicateFake {
    #[input(fake = 1, fake = 2)]
    quantity: u32,
}

#[derive(Input)]
struct FileFieldFake {
    #[input(max_size = "1MB", types("image/png"), fake = None)]
    photo: Option<File>,
}

#[derive(Input)]
struct InputWithFileAndFake {
    #[input(max_size = "1MB", types("image/png"))]
    photo: File,
    #[input(fake = 1)]
    quantity: u32,
}

#[derive(Input)]
struct RefusedFake {
    #[input(
        refuse(ends_with("@gmail.com"), message = "must be a work address"),
        fake = "ana@GMAIL.com"
    )]
    contact: String,
}

fn main() {}
