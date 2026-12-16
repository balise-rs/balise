use balise::prelude::*;

#[derive(Input)]
#[input(at_least_one(url, contnt))]
struct UnknownName {
    url: Option<String>,
    content: Option<String>,
}

#[derive(Input)]
#[input(at_least_one(url, name))]
struct RequiredField {
    url: Option<String>,
    name: String,
}

#[derive(Input)]
#[input(at_least_one(url, name))]
struct DefaultField {
    url: Option<String>,
    #[input(default = "a")]
    name: Option<String>,
}

#[derive(Input)]
#[input(at_least_one(url, name))]
struct PatchField {
    url: Option<String>,
    name: Patch<Option<String>>,
}

#[derive(Input)]
#[input(at_least_one(url, scan))]
struct FileField {
    url: Option<String>,
    #[input(max_size = "1 MB", types("image/png"))]
    scan: Option<File>,
}

#[derive(Input)]
#[input(at_least_one(url))]
struct SingleName {
    url: Option<String>,
    content: Option<String>,
}

#[derive(Input)]
#[input(at_least_one(url, url))]
struct RepeatedName {
    url: Option<String>,
    content: Option<String>,
}

#[derive(Input)]
#[input(at_least_one(url, content), at_least_one(content, url))]
struct SameGroupTwice {
    url: Option<String>,
    content: Option<String>,
}

#[derive(Input)]
#[input(at_least_one(url, content))]
struct NoFake {
    #[input(fake = None)]
    url: Option<String>,
    #[input(fake = None)]
    content: Option<String>,
}

fn main() {}
