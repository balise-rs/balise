//! Datasets of a dev build: `seed <name>` empties the database and loads one, for `balise
//! seed`; a new database gets `dev` when the app starts.

// In dev commands only: the size of an `Event` costs nothing there.
#![allow(clippy::result_large_err)]

use balise_core::config::Environment;
use balise_core::config::load::Files;
use balise_core::error::Error;
use balise_core::error_codes::{DEV0013, DEV0014};
use balise_core::event::{Event, Level};
use balise_core::fake;
use balise_core::json::Value;
use balise_core::registry::{self, Seed};

/// `seed <name>`: connects as the app does, empties the database, then loads the dataset.
pub fn command(
    files: Files,
    build: Environment,
    variables: &[(String, String)],
    name: &str,
) -> i32 {
    let config = match crate::introspect::load_config(&files, build, variables) {
        Ok(config) => config,
        Err(event) => return crate::introspect::failed(&event),
    };
    let seed = match find(name) {
        Ok(seed) => seed,
        Err(event) => return crate::introspect::failed(&event),
    };
    // One thread, so that the dataset draws the same values each time.
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let event = Event::new(Level::Error, "The runtime cannot start").with_cause(error);
            return crate::introspect::failed(&event);
        }
    };
    let loaded = runtime.block_on(async {
        for check in registry::startup_checks() {
            check()?;
        }
        for task in registry::startup_tasks() {
            task(&config, &files).await?;
        }
        balise_core::state::create(&balise_core::state::STATES, registry::routes(), &config)
            .await?;
        load(seed, true).await
    });
    match loaded {
        Ok(()) => {
            crate::introspect::print(&Value::Object(vec![(
                "seed".into(),
                Value::String(seed.name.to_string()),
            )]));
            0
        }
        Err(event) => crate::introspect::failed(&event),
    }
}

/// In a new database, the `dev` dataset, when the app has one.
pub async fn new_database() {
    if !registry::new_database() {
        return;
    }
    let Some(seed) = registry::seeds().iter().find(|seed| seed.name == "dev") else {
        return;
    };
    // On a thread of its own, so that it draws the same values each time.
    let loaded = tokio::task::block_in_place(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| {
                Event::new(Level::Error, "The runtime cannot start").with_cause(error)
            })?;
        runtime.block_on(load(seed, false))
    });
    match loaded {
        Ok(()) => Event::new(
            Level::Info,
            format!(
                "The dev database is new: the dataset `dev` of {}:{} is loaded",
                seed.file, seed.line
            ),
        )
        .emit(),
        Err(event) => event.emit(),
    }
}

/// The dataset `name`, or `DEV0013` with those the app has.
fn find(name: &str) -> Result<&'static Seed, Event> {
    let seeds = registry::seeds();
    seeds.iter().find(|seed| seed.name == name).ok_or_else(|| {
        let known: Vec<String> = seeds.iter().map(|s| format!("`{}`", s.name)).collect();
        let known = match known.is_empty() {
            true => "it has none in `src/seeds/`".to_string(),
            false => format!("it has {}", known.join(", ")),
        };
        Event::coded(Level::Error, DEV0013, &[("name", name), ("known", &known)])
    })
}

/// Loads `seed` in one transaction, after deleting every row when `reset`.
async fn load(seed: &'static Seed, reset: bool) -> Result<(), Event> {
    fake::reseed(fake::seed_of_dataset(seed.name));
    let work = Box::pin(async move {
        if reset {
            for reset in registry::data_resets() {
                reset().await?;
            }
        }
        (seed.run)().await
    });
    registry::task_scoped(work).await.map_err(|error: Error| {
        let location = format!("{}:{}", seed.file, seed.line);
        let cause = error.event().render_text(false);
        Event::coded(
            Level::Error,
            DEV0014,
            &[
                ("name", seed.name),
                ("cause", &cause),
                ("location", &location),
            ],
        )
    })
}
