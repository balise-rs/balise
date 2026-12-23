use balise::prelude::*;

#[derive(CommandArgs)]
struct Nothing;

/// Seeds the catalog.
#[balise::command]
async fn seed(_: Nothing) -> Result<()> {
    Ok(())
}

/// A name of a dev build, refused in every build.
#[balise::command]
async fn check_draft(_: Nothing) -> Result<()> {
    Ok(())
}

fn main() {}
