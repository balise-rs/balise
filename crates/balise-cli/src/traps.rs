//! The hallucination traps: names agents bring from other frameworks, and what to write in
//! Balise instead. `balise check` rewrites the compiler's error on one of them, and
//! `balise search` answers with it.

/// Names agents bring from other frameworks: the name, where it comes from, and the Balise
/// way. Built from agent evaluations; a name is a crate, a type, a trait or a macro.
pub const TRAPS: &[(&str, &str, &str)] = &[
    (
        "axum",
        "Axum",
        "Use `balise::prelude::*`: a route is an `async fn` with `#[get(\"/path\")]`, `#[post(\"/path\")]`…, found on its own.",
    ),
    (
        "actix_web",
        "Actix Web",
        "Use `balise::prelude::*`: a route is an `async fn` with `#[get(\"/path\")]`, `#[post(\"/path\")]`…, found on its own.",
    ),
    (
        "rocket",
        "Rocket",
        "Use `balise::prelude::*`: a route is an `async fn` with `#[get(\"/path\")]`, `#[post(\"/path\")]`…, found on its own.",
    ),
    (
        "warp",
        "warp",
        "Use `balise::prelude::*`: a route is an `async fn` with `#[get(\"/path\")]`, `#[post(\"/path\")]`…, found on its own.",
    ),
    (
        "tokio",
        "Tokio, which Balise runs for you",
        "`balise::run!()` starts the runtime; run background work with `balise::spawn`, and blocking code with `balise::blocking`.",
    ),
    (
        "Json",
        "Axum and Actix Web",
        "Take a request's body as `Body<T>`, where `T` derives `Input`; return a struct that derives `Output`. Balise reads and writes the JSON.",
    ),
    (
        "Router",
        "Axum",
        "Routes are not registered: `#[get(\"/path\")]` on an `async fn` is enough, in a module declared in `main.rs`.",
    ),
    (
        "IntoResponse",
        "Axum",
        "Return a struct that derives `Output`, `Created<T>`, `NoContent` or `Redirect`, or a `Result` of one of these.",
    ),
    (
        "HttpResponse",
        "Actix Web",
        "Return a struct that derives `Output`, `Created<T>`, `NoContent` or `Redirect`, or a `Result` of one of these.",
    ),
    (
        "Responder",
        "Actix Web",
        "Return a struct that derives `Output`, `Created<T>`, `NoContent` or `Redirect`, or a `Result` of one of these.",
    ),
    (
        "StatusCode",
        "Axum and the `http` crate",
        "Return `Created<T>` or `NoContent` for success statuses; an error's status comes from its `#[derive(AppError)]` declaration.",
    ),
    (
        "Serialize",
        "serde",
        "Derive `Input` for what a request sends and `Output` for what a response returns.",
    ),
    (
        "Deserialize",
        "serde",
        "Derive `Input` for what a request sends and `Output` for what a response returns.",
    ),
    (
        "serde",
        "serde",
        "Derive `Input` for what a request sends and `Output` for what a response returns.",
    ),
    (
        "serde_json",
        "serde_json",
        "Derive `Input` for what a request sends and `Output` for what a response returns: Balise reads and writes the JSON.",
    ),
];

/// The trap for a name, whole or by its last or first segment: `axum::Json` is Axum's `Json`. The
/// case counts: `router` may well be a variable of the project.
pub fn find(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    find_in(name, str::eq)
}

/// [`find`], in any case: for a name someone searches.
pub fn find_any_case(name: &str) -> Option<(&'static str, &'static str, &'static str)> {
    find_in(name, str::eq_ignore_ascii_case)
}

fn find_in(
    name: &str,
    same: fn(&str, &str) -> bool,
) -> Option<(&'static str, &'static str, &'static str)> {
    let first = name.split("::").next().unwrap_or(name);
    [name, name.rsplit("::").next().unwrap_or(name), first]
        .iter()
        .find_map(|candidate| TRAPS.iter().find(|(trap, _, _)| same(trap, candidate)))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traps_match_the_most_precise_segment() {
        assert_eq!(find("axum::Json").map(|t| t.0), Some("Json"));
        assert_eq!(find("axum::serve").map(|t| t.0), Some("axum"));
        assert_eq!(find("Json").map(|t| t.1), Some("Axum and Actix Web"));
        assert_eq!(find("serde::Serialize").map(|t| t.0), Some("Serialize"));
        assert!(find("Order").is_none());
        // A variable of the project, for `balise check`; a name searched, for `balise search`.
        assert!(find("router").is_none());
        assert_eq!(find_any_case("router").map(|t| t.0), Some("Router"));
    }
}
