//! `balise add postgis`: switches the dev database of a project on PostgreSQL to the PostGIS
//! image, checks that it works, and puts everything back when a step fails. The images are
//! the ones of the template of `compose.yaml`, which pins them once.

use std::path::Path;

use balise_core::error_codes::{DEV0037, DEV0038, DEV0039};
use balise_core::json::{Number, Value};

use crate::dev::docker::Compose;
use crate::{Context, Failure, Report, project};

/// The template of `compose.yaml`: the one place the images are pinned.
const TEMPLATE: &str = include_str!("../template/compose.yaml.tpl");

/// What is left to do outside dev, said once on success.
const PRODUCTION: &str = "The production server needs PostGIS too: on a managed host, enable it in its console; otherwise run `CREATE EXTENSION postgis;` as an administrator, in the app's database.";

/// The two images of the template, with their digests: `postgres:19@sha256:…` and
/// `postgis/postgis:19-3.7@sha256:…`.
pub struct Images {
    pub postgres: String,
    pub postgis: String,
}

impl Images {
    pub fn of_template() -> Images {
        let pinned = |prefix: &str| {
            TEMPLATE
                .lines()
                .find_map(|line| line.trim().strip_prefix(&format!("image: {prefix}")))
                .map(|rest| format!("{prefix}{}", rest.trim()))
                .unwrap_or_else(|| panic!("the template of compose.yaml has no `{prefix}` image"))
        };
        Images {
            postgres: pinned("postgres:"),
            postgis: pinned("postgis/postgis:"),
        }
    }

    /// `19`, the major version of both.
    pub fn major(&self) -> String {
        tag(&self.postgres)
            .trim_start_matches("postgres:")
            .to_string()
    }

    /// `postgis/postgis:19-3.7`, as the messages and the documents name it.
    pub fn postgis_tag(&self) -> &str {
        tag(&self.postgis)
    }
}

/// An image without its digest.
fn tag(image: &str) -> &str {
    image.split('@').next().unwrap_or(image)
}

/// The `image:` line of the `db` service in a `compose.yaml`: its line number and its value.
fn db_image(compose: &str) -> Option<(usize, &str)> {
    let mut in_db = false;
    for (number, line) in compose.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - trimmed.len();
        if indent <= 2 {
            in_db = indent == 2 && trimmed.trim_end() == "db:";
        } else if in_db && indent > 2 {
            if let Some(value) = trimmed.strip_prefix("image:") {
                return Some((number, value.trim()));
            }
        }
    }
    None
}

/// `compose` with the image of `db` replaced by `image`, all else as it was.
fn with_db_image(compose: &str, line: usize, image: &str) -> String {
    compose
        .split_inclusive('\n')
        .enumerate()
        .map(|(number, text)| match number == line {
            true => {
                let indent = &text[..text.len() - text.trim_start().len()];
                let end = &text[text.trim_end().len()..];
                format!("{indent}image: {image}{end}")
            }
            false => text.to_string(),
        })
        .collect()
}

/// What `compose.yaml` has as the image of `db`.
#[derive(Debug, PartialEq)]
enum Db<'a> {
    /// The template's PostgreSQL image, with or without its digest: it can be replaced.
    Plain(usize),
    /// A PostGIS image already.
    PostGis(&'a str),
    /// Anything else: what the message says, and the edit to make by hand.
    Other { found: String, edit: String },
}

fn classify<'a>(compose: &'a str, images: &Images) -> Db<'a> {
    let major = images.major();
    let Some((line, image)) = db_image(compose) else {
        return Db::Other {
            found: "it has no `db` service with an `image:`".into(),
            edit: format!(
                "give the project a `db` service with `image: {}`, as `balise new --db postgis` writes it",
                images.postgis_tag()
            ),
        };
    };
    let name = tag(image);
    if name == format!("postgres:{major}") {
        return Db::Plain(line);
    }
    if name.starts_with("postgis/postgis:") {
        return Db::PostGis(image);
    }
    let edit = match name.strip_prefix("postgres:") {
        Some(other) if other.chars().all(|c| c.is_ascii_digit()) => format!(
            "use a `postgis/postgis:{other}-<version>` image of the same major version as the data of the `db` volume (for `postgres:{major}`, `image: {}`)",
            images.postgis_tag()
        ),
        _ => format!(
            "replace `image: {image}` with a `postgis/postgis` image of the same major version as the data of the `db` volume (for `postgres:{major}`, `image: {}`)",
            images.postgis_tag()
        ),
    };
    Db::Other {
        found: format!("it has `image: {image}`"),
        edit,
    }
}

pub fn run(context: &mut Context, root: &Path) -> Result<Report, Failure> {
    let refuse = |cause: &str| Failure::problem(DEV0037, &[("cause", cause)], &[]);
    if !project::has_orm(root) {
        return Err(refuse("the project has no `orm` module, so no database"));
    }
    if !project::uses_postgres(root) {
        return Err(refuse("this project is on SQLite, which has no PostGIS"));
    }
    let images = Images::of_template();
    let path = root.join("compose.yaml");
    let original = std::fs::read_to_string(&path).unwrap_or_default();
    let line = match classify(&original, &images) {
        Db::PostGis(image) => {
            return Ok(Report::new(
                format!("The `db` service already uses `{image}`: nothing to change."),
                Value::Object(vec![
                    ("changed".into(), Value::Bool(false)),
                    ("image".into(), Value::String(image.to_string())),
                ]),
            ));
        }
        Db::Other { found, edit } => {
            return Err(Failure::problem(
                DEV0038,
                &[("major", &images.major()), ("found", &found)],
                &[("edit", &edit)],
            ));
        }
        Db::Plain(line) => line,
    };

    let machine = context.machine;
    let compose = Compose::new(root, machine, context.color)?;
    let previous = std::fs::read(&path).ok();
    if std::fs::write(&path, with_db_image(&original, line, &images.postgis)).is_err() {
        return Err(stopped(
            "backup",
            "`compose.yaml` cannot be written",
            "Nothing was changed.",
        ));
    }

    let failed = |step: &str, cause: &str| {
        // Back to the previous file and image: the volume was never touched.
        let file = match &previous {
            Some(content) => std::fs::write(&path, content).is_ok(),
            None => false,
        };
        let image = file && compose.recreate_database(machine).is_ok();
        let restored = match (file, image) {
            (true, true) => "`compose.yaml` and the `db` service are as they were.".to_string(),
            (true, false) => "`compose.yaml` is as it was, but `db` could not be recreated on its previous image: run `docker compose up --detach --force-recreate db`.".to_string(),
            _ => "`compose.yaml` could not be restored: put the `image:` of the `db` service back to what it was, then run `docker compose up --detach --force-recreate db`.".to_string(),
        };
        stopped(step, cause, &restored)
    };

    if let Err(cause) = compose.recreate_database(machine) {
        return Err(failed("recreate", &cause));
    }
    if let Err(cause) = compose.database_ready(machine) {
        return Err(failed("pg_isready", &cause));
    }
    let listed = compose
        .database_sql(
            machine,
            "SELECT count(*) FROM pg_available_extensions WHERE name = 'postgis'",
        )
        .map_err(|cause| failed("available", &cause))?;
    if listed != "1" {
        return Err(failed(
            "available",
            "`postgis` is not in `pg_available_extensions` of this image",
        ));
    }
    compose
        .database_sql(
            machine,
            "BEGIN; CREATE EXTENSION IF NOT EXISTS postgis; ROLLBACK;",
        )
        .map_err(|cause| failed("create", &cause))?;
    let migrations = compose
        .database_sql(
            machine,
            "SELECT to_regclass('balise_migrations') IS NOT NULL",
        )
        .map_err(|cause| failed("data", &cause))?;
    let applied = match migrations.as_str() {
        "t" => Some(
            compose
                .database_sql(machine, "SELECT count(*) FROM balise_migrations")
                .map_err(|cause| failed("data", &cause))?,
        ),
        _ => None,
    };

    let mut text = format!(
        "The `db` service now uses `{}` (it had `{}`), on the same volume.\nChecked: `pg_isready`, `postgis` available, `CREATE EXTENSION postgis` allowed (rolled back)",
        images.postgis_tag(),
        previous_image(&original, line),
    );
    match &applied {
        Some(count) => text.push_str(&format!(
            ", the data still reads ({count} migrations applied).\n"
        )),
        None => text.push_str(".\n"),
    }
    text.push_str(PRODUCTION);
    Ok(Report::new(
        text,
        Value::Object(vec![
            ("changed".into(), Value::Bool(true)),
            ("image".into(), Value::String(images.postgis_tag().into())),
            (
                "migrations".into(),
                match applied.and_then(|count| count.parse::<i64>().ok()) {
                    Some(count) => Value::Number(Number::Integer(count)),
                    None => Value::Null,
                },
            ),
            ("production".into(), Value::String(PRODUCTION.into())),
        ]),
    ))
}

fn previous_image(compose: &str, line: usize) -> String {
    compose
        .lines()
        .nth(line)
        .and_then(|l| l.trim().strip_prefix("image:"))
        .map(|image| tag(image.trim()).to_string())
        .unwrap_or_default()
}

/// A failure of a step, and what became of the previous state.
fn stopped(step: &str, cause: &str, restored: &str) -> Failure {
    Failure::problem(
        DEV0039,
        &[("step", step), ("cause", cause), ("restored", restored)],
        &[],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPOSE: &str = "services:\n  app:\n    image: app\n  # the db\n  db:\n    image: postgres:19@sha256:abc # kept\n    environment:\n      - A=1\nvolumes:\n  db:\n";

    #[test]
    fn the_images_are_the_ones_of_the_template() {
        let images = Images::of_template();
        assert_eq!(images.major(), "19");
        assert!(images.postgis.contains("@sha256:"));
        assert!(images.postgres.contains("@sha256:"));
        assert!(images.postgis_tag().starts_with("postgis/postgis:19-"));
    }

    #[test]
    fn the_db_image_is_found_in_its_service_only() {
        assert_eq!(
            db_image(COMPOSE),
            Some((5, "postgres:19@sha256:abc # kept"))
        );
        assert_eq!(db_image("services:\n  app:\n    image: x\n"), None);
    }

    #[test]
    fn only_the_image_line_changes() {
        let changed = with_db_image(COMPOSE, 5, "postgis/postgis:19-3.7@sha256:def");
        assert_eq!(
            changed,
            COMPOSE.replace(
                "postgres:19@sha256:abc # kept",
                "postgis/postgis:19-3.7@sha256:def"
            )
        );
    }

    #[test]
    fn the_image_is_classified() {
        let images = Images::of_template();
        let of = |image: &str| {
            classify_text(&format!("services:\n  db:\n    image: {image}\n"), &images)
        };
        assert_eq!(of("postgres:19"), "plain");
        assert_eq!(of("postgres:19@sha256:abc"), "plain");
        assert_eq!(of("postgis/postgis:18-3.6"), "postgis");
        assert_eq!(of("postgres:18"), "other");
        assert_eq!(of("postgres:19-alpine"), "other");
        assert_eq!(of("ghcr.io/me/postgres:19"), "other");
        assert_eq!(classify_text("services:\n  app:\n", &images), "other");
    }

    fn classify_text(compose: &str, images: &Images) -> &'static str {
        match classify(compose, images) {
            Db::Plain(_) => "plain",
            Db::PostGis(_) => "postgis",
            Db::Other { .. } => "other",
        }
    }
}
