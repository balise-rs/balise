use balise::prelude::*;

#[derive(CommandArgs)]
struct Nothing;

/// Not async.
#[balise::command]
fn sync(_: Nothing) -> Result<()> {
    Ok(())
}

#[balise::command]
async fn without_a_doc(_: Nothing) -> Result<()> {
    Ok(())
}

/// Without arguments.
#[balise::command]
async fn without_arguments() -> Result<()> {
    Ok(())
}

/// A parameter that is no service.
#[balise::command]
async fn no_service(_: Nothing, name: String) -> Result<()> {
    Ok(())
}

/// Takes arguments that are none.
#[balise::command]
async fn no_arguments_struct(name: String) -> Result<()> {
    Ok(())
}

fn main() {}
