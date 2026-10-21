//! What `#[balise::test]` runs: a runtime of its own, the seed of the test's fake values, and
//! with `db: Db`, a database of its own, dropped when the test ends, passed or not.

use std::future::Future;

use balise_core::error::Error;

/// What a test returns: nothing, or a `Result`, whose error fails it.
pub trait Outcome {
    fn check(self);
}

impl Outcome for () {
    fn check(self) {}
}

impl Outcome for Result<(), Error> {
    #[track_caller]
    fn check(self) {
        if let Err(error) = self {
            panic!("{}", error.event().render_text(false));
        }
    }
}

/// Runs a test without a database.
pub fn run<Fut>(name: &'static str, body: impl FnOnce() -> Fut)
where
    Fut: Future<Output: Outcome>,
{
    balise_engine::run_test(name, async move { body().await.check() });
}

/// Runs a test with a database of its own.
#[cfg(feature = "orm")]
pub fn run_with_db<Fut>(
    files: balise_core::config::load::Files,
    name: &'static str,
    body: impl FnOnce(balise_orm::Db) -> Fut,
) where
    Fut: Future<Output: Outcome>,
{
    #[cfg(any(feature = "postgres", feature = "sqlite"))]
    balise_engine::run_test(name, database::within(files, body));
    #[cfg(not(any(feature = "postgres", feature = "sqlite")))]
    {
        let _ = (files, name, body);
        let event = balise_core::event::Event::coded(
            balise_core::event::Level::Error,
            balise_core::error_codes::DB0015,
            &[("engine", "the database")],
        );
        panic!("{}", event.render_text(false));
    }
}

#[cfg(any(feature = "postgres", feature = "sqlite"))]
mod database {
    use std::future::Future;
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use balise_core::config::load::{self, Files, Mode};
    use balise_core::config::{Config, Environment};
    use balise_orm::testing::TestDatabase;

    use super::Outcome;

    /// The test, on a database of its own, dropped after it, passed or not.
    pub async fn within<Fut>(files: Files, body: impl FnOnce(balise_orm::Db) -> Fut)
    where
        Fut: Future<Output: Outcome>,
    {
        let config = config(&files);
        let database = match TestDatabase::open(&config, &files).await {
            Ok(database) => database,
            Err(event) => panic!("{}", event.render_text(false)),
        };
        let result = Catch(Box::pin(async { body(database.db()).await.check() })).await;
        database.close().await;
        if let Err(panic) = result {
            resume_unwind(panic);
        }
    }

    /// The configuration of the `test` environment: `balise.toml`, and the variables.
    fn config(files: &Files) -> Config {
        let variables: Vec<(String, String)> = std::env::vars().collect();
        match load::load(
            files,
            Environment::Test,
            Environment::Test,
            &variables,
            Mode::Start,
        ) {
            Ok(loaded) => loaded.config,
            Err(events) => {
                let text: Vec<String> = events.iter().map(|e| e.render_text(false)).collect();
                panic!("{}", text.join("\n"));
            }
        }
    }

    /// A future whose panic is caught, so that the database is dropped after a failed test.
    struct Catch<'a>(Pin<Box<dyn Future<Output = ()> + 'a>>);

    impl Future for Catch<'_> {
        type Output = Result<(), Box<dyn std::any::Any + Send>>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            match catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
                Ok(Poll::Ready(())) => Poll::Ready(Ok(())),
                Ok(Poll::Pending) => Poll::Pending,
                Err(panic) => Poll::Ready(Err(panic)),
            }
        }
    }
}
