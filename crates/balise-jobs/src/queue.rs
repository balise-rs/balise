//! The queue: `balise_jobs`, a table of Balise's registered as the app's models are, so
//! that the migrations create it. A job is written there in the transaction of what
//! enqueues it; a worker claims the jobs due with a lease, runs them, and deletes each in
//! the transaction of its own writes. A worker stopped while it runs leaves its jobs to be
//! claimed again after the lease. With several instances, a job is claimed by one only
//! (`FOR UPDATE SKIP LOCKED` on PostgreSQL; SQLite has one writer).

use std::fmt::Write as _;
use std::time::Duration;

use balise_core::error::Error;
use balise_core::error_codes::DB0027;
use balise_core::shape::{Shape, Shaped, Stored};
use balise_core::time::DateTime;
use balise_orm::{
    Db, Engine, FieldInfo, IndexInfo, KeyCondition, KeyValue, ModelInfo, Ownership, Row, row_column,
};
use sha2::{Digest, Sha256};

use crate::settings::settings;

/// The prefix of the ids of jobs: `job_01jb8xk3m2f7q9t0v5n6c4d2ha`.
const PREFIX: &str = "job";

/// How long past the longest time limit a claim holds its jobs.
const MARGIN: Duration = Duration::from_secs(60);

/// How many given-up and queued jobs a listing returns.
pub(crate) const LISTED: i64 = 500;

balise_orm::__register_model!(
    JOBS,
    ModelInfo {
        name: "BaliseJobs",
        table: "balise_jobs",
        prefix: PREFIX,
        ownership: Ownership::Public,
        fields,
        indexes: &[
            IndexInfo {
                columns: &["run_at"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["claim"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["job"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["job", "unique_key"],
                unique: true,
                when: &[
                    KeyCondition {
                        column: "unique_key",
                        not: true,
                        value: KeyValue::Null,
                    },
                    KeyCondition {
                        column: "failed_at",
                        not: false,
                        value: KeyValue::Null,
                    },
                ],
            },
        ],
        file: "balise-jobs",
        line: 0,
        expected_rows: None,
    }
);

fn fields() -> Vec<FieldInfo> {
    let field = |name: &'static str, shape: Shape| FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    };
    let optional = |shape| Shape::Optional(Box::new(shape));
    vec![
        field("id", Shape::Id { prefix: PREFIX }),
        // The module path of the function.
        field("job", Shape::Text),
        field("payload", Shape::Text),
        // Present for `#[balise::job(unique)]`: SHA-256 hex digest of `payload`.
        field("unique_key", optional(Shape::Text)),
        // Counted when a worker takes the job, so that a job that stops the process cannot
        // run forever.
        field(
            "attempts",
            Shape::Integer {
                bits: 32,
                signed: false,
            },
        ),
        field("run_at", Shape::DateTime),
        // Who holds it, and until when: a worker running it.
        field("claim", optional(Shape::Text)),
        field("claimed_until", optional(Shape::DateTime)),
        // Given up: when, and why.
        field("failed_at", optional(Shape::DateTime)),
        field("error", optional(Shape::Text)),
        field("created_at", Shape::DateTime),
    ]
}

/// A job's id.
pub(crate) struct RowId(pub(crate) u128);

impl RowId {
    pub(crate) fn new() -> RowId {
        RowId(uuid::Uuid::now_v7().as_u128())
    }

    pub(crate) fn text(&self) -> String {
        balise_orm::internal_id_text(PREFIX, self.0)
    }

    pub(crate) fn parse(text: &str) -> Option<RowId> {
        balise_orm::internal_id_bits(PREFIX, text).map(RowId)
    }
}

impl Shaped for RowId {
    fn shape() -> Shape {
        Shape::Id { prefix: PREFIX }
    }
    fn store(&self) -> Stored {
        Stored::Uuid(self.0)
    }
    fn load(value: Stored) -> Result<RowId, String> {
        balise_orm::load_bits(value).map(RowId)
    }
}

/// Fixed-length key for `#[balise::job(unique)]`: 64 lowercase hex characters of SHA-256,
/// avoiding PostgreSQL's B-tree index entry size limit on large payloads.
fn unique_key(payload: &str) -> String {
    let digest = Sha256::digest(payload.as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// What `write` did: the job's id, and whether a new row was inserted.
pub(crate) struct Written {
    pub(crate) id: String,
    pub(crate) queued: bool,
}

struct ExistingId {
    id: RowId,
}

impl Row for ExistingId {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<ExistingId, String> {
        Ok(ExistingId {
            id: row_column(names, &mut values, "id")?,
        })
    }
}

struct FailedJobName {
    job: String,
}

impl Row for FailedJobName {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<FailedJobName, String> {
        Ok(FailedJobName {
            job: row_column(names, &mut values, "job")?,
        })
    }
}

/// Writes a job to the queue, in the transaction of the request or task. For a `unique` job,
/// skips inserting when an equal payload of the same job is already pending (`failed_at IS
/// NULL`) and returns the pending job's id instead.
pub(crate) async fn write(
    db: Db,
    job: &str,
    payload: String,
    unique: bool,
    run_at: DateTime,
) -> Result<Written, Error> {
    if !unique {
        let id = RowId::new();
        let text = id.text();
        db.execute(
            "INSERT INTO balise_jobs (id, job, payload, attempts, run_at, created_at) VALUES ($1, $2, $3, 0, $4, $5)",
            (id, job.to_string(), payload, run_at, DateTime::now()),
        )
        .await?;
        return Ok(Written {
            id: text,
            queued: true,
        });
    }
    let key = unique_key(&payload);
    for _ in 0..3 {
        let id = RowId::new();
        let text = id.text();
        let inserted = db
            .execute(
                "INSERT INTO balise_jobs (id, job, payload, unique_key, attempts, run_at, created_at) VALUES ($1, $2, $3, $4, 0, $5, $6) ON CONFLICT (job, unique_key) WHERE unique_key IS NOT NULL AND failed_at IS NULL DO NOTHING",
                (
                    id,
                    job.to_string(),
                    payload.clone(),
                    key.clone(),
                    run_at,
                    DateTime::now(),
                ),
            )
            .await?;
        if inserted == 1 {
            return Ok(Written {
                id: text,
                queued: true,
            });
        }
        let existing: Vec<ExistingId> = db
            .sql(
                "SELECT id FROM balise_jobs WHERE job = $1 AND unique_key = $2 AND failed_at IS NULL LIMIT 1",
                (job.to_string(), key.clone()),
            )
            .await?;
        if let Some(row) = existing.into_iter().next() {
            return Ok(Written {
                id: row.id.text(),
                queued: false,
            });
        }
    }
    let id = RowId::new();
    let text = id.text();
    db.execute(
        "INSERT INTO balise_jobs (id, job, payload, unique_key, attempts, run_at, created_at) VALUES ($1, $2, $3, $4, 0, $5, $6)",
        (id, job.to_string(), payload, key, run_at, DateTime::now()),
    )
    .await?;
    Ok(Written {
        id: text,
        queued: true,
    })
}

/// A job claimed by this worker.
pub(crate) struct Claimed {
    pub(crate) id: RowId,
    pub(crate) job: String,
    pub(crate) payload: String,
    /// Counting this one.
    pub(crate) attempts: u32,
    pub(crate) claim: String,
}

struct Taken {
    id: RowId,
    job: String,
    payload: String,
    attempts: u32,
}

impl Row for Taken {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<Taken, String> {
        Ok(Taken {
            id: row_column(names, &mut values, "id")?,
            job: row_column(names, &mut values, "job")?,
            payload: row_column(names, &mut values, "payload")?,
            attempts: row_column(names, &mut values, "attempts")?,
        })
    }
}

/// How long a claim holds its jobs: past the longest time limit of a job.
fn lease() -> Duration {
    let longest = balise_core::registry::jobs()
        .iter()
        .filter_map(|job| job.timeout)
        .chain([settings(|s| s.timeout)])
        .max()
        .unwrap_or_default();
    longest + MARGIN
}

/// Claims up to `limit` jobs that no worker holds and whose time is before `until`: the
/// worker passes now, a test the far future.
pub(crate) async fn claim(db: Db, limit: u32, until: DateTime) -> Result<Vec<Claimed>, Error> {
    let claim = uuid::Uuid::now_v7().simple().to_string();
    let now = DateTime::now();
    let sql = match db.engine() {
        Engine::Postgres => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE failed_at IS NULL AND run_at <= $3 AND (claimed_until IS NULL OR claimed_until < $4) ORDER BY run_at LIMIT $5 FOR UPDATE SKIP LOCKED)"
        }
        Engine::Sqlite => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE failed_at IS NULL AND run_at <= $3 AND (claimed_until IS NULL OR claimed_until < $4) ORDER BY run_at LIMIT $5)"
        }
    };
    let held = db
        .execute(
            sql,
            (claim.clone(), now + lease(), until, now, i64::from(limit)),
        )
        .await?;
    if held == 0 {
        return Ok(Vec::new());
    }
    let taken: Vec<Taken> = db
        .sql(
            "SELECT id, job, payload, attempts FROM balise_jobs WHERE claim = $1 ORDER BY run_at",
            (claim.clone(),),
        )
        .await?;
    Ok(taken
        .into_iter()
        .map(|taken| Claimed {
            id: taken.id,
            job: taken.job,
            payload: taken.payload,
            attempts: taken.attempts,
            claim: claim.clone(),
        })
        .collect())
}

/// Deletes a job that ran: in the transaction of its writes. `false` when another worker
/// holds it now.
pub(crate) async fn finish(db: Db, id: RowId, claim: &str) -> Result<bool, Error> {
    let deleted = db
        .execute(
            "DELETE FROM balise_jobs WHERE id = $1 AND claim = $2",
            (id, claim.to_string()),
        )
        .await?;
    Ok(deleted == 1)
}

/// Puts a job that failed back, to run at `at`.
pub(crate) async fn later(
    db: Db,
    claimed: &Claimed,
    at: DateTime,
    cause: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE balise_jobs SET run_at = $1, claim = NULL, claimed_until = NULL, error = $2 WHERE id = $3 AND claim = $4",
        (
            at,
            cause.to_string(),
            RowId(claimed.id.0),
            claimed.claim.clone(),
        ),
    )
    .await?;
    Ok(())
}

/// Gives a job up: it stays in the table, with its error.
pub(crate) async fn give_up(db: Db, claimed: &Claimed, cause: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE balise_jobs SET failed_at = $1, claim = NULL, claimed_until = NULL, error = $2 WHERE id = $3 AND claim = $4",
        (
            DateTime::now(),
            cause.to_string(),
            RowId(claimed.id.0),
            claimed.claim.clone(),
        ),
    )
    .await?;
    Ok(())
}

/// A job in the table, as a listing shows it.
pub(crate) struct Listed {
    pub(crate) id: String,
    pub(crate) job: String,
    pub(crate) payload: String,
    pub(crate) attempts: u32,
    pub(crate) run_at: DateTime,
    /// Whether a worker holds it: `balise jobs` says which are running.
    #[cfg_attr(not(feature = "dev"), allow(dead_code))]
    pub(crate) claimed_until: Option<DateTime>,
    pub(crate) failed_at: Option<DateTime>,
    pub(crate) error: Option<String>,
    pub(crate) created_at: DateTime,
}

impl Row for Listed {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<Listed, String> {
        let id: RowId = row_column(names, &mut values, "id")?;
        Ok(Listed {
            id: id.text(),
            job: row_column(names, &mut values, "job")?,
            payload: row_column(names, &mut values, "payload")?,
            attempts: row_column(names, &mut values, "attempts")?,
            run_at: row_column(names, &mut values, "run_at")?,
            claimed_until: row_column(names, &mut values, "claimed_until")?,
            failed_at: row_column(names, &mut values, "failed_at")?,
            error: row_column(names, &mut values, "error")?,
            created_at: row_column(names, &mut values, "created_at")?,
        })
    }
}

/// The jobs in the table, the oldest first: those given up only, or all of them.
pub(crate) async fn list(db: Db, failed_only: bool) -> Result<Vec<Listed>, Error> {
    match failed_only {
        true => {
            db.sql(
                "SELECT id, job, payload, attempts, run_at, claimed_until, failed_at, error, created_at FROM balise_jobs WHERE failed_at IS NOT NULL ORDER BY failed_at DESC, id LIMIT $1",
                (LISTED,),
            )
            .await
        }
        false => {
            db.sql(
                "SELECT id, job, payload, attempts, run_at, claimed_until, failed_at, error, created_at FROM balise_jobs ORDER BY created_at, id LIMIT $1",
                (LISTED,),
            )
            .await
        }
    }
}

/// What a retry found.
pub(crate) enum Retried {
    /// The job is back in the queue.
    Queued,
    /// An equal pending unique job is already in the queue.
    AlreadyPending { job: String },
    /// Not a job given up: unknown, still queued, or already done.
    NotFailed,
}

/// Puts a job given up back in the queue with all its attempts.
pub(crate) async fn retry(db: Db, id: RowId) -> Result<Retried, Error> {
    let existing: Vec<FailedJobName> = db
        .sql(
            "SELECT job FROM balise_jobs WHERE id = $1 AND failed_at IS NOT NULL",
            (RowId(id.0),),
        )
        .await?;
    let Some(row) = existing.into_iter().next() else {
        return Ok(Retried::NotFailed);
    };
    let update = db
        .execute(
            "UPDATE balise_jobs SET failed_at = NULL, error = NULL, attempts = 0, claim = NULL, claimed_until = NULL, run_at = $1 WHERE id = $2 AND failed_at IS NOT NULL AND (unique_key IS NULL OR NOT EXISTS (SELECT 1 FROM balise_jobs AS pending WHERE pending.job = balise_jobs.job AND pending.unique_key = balise_jobs.unique_key AND pending.failed_at IS NULL))",
            (DateTime::now(), RowId(id.0)),
        )
        .await;
    match update {
        Ok(1) => return Ok(Retried::Queued),
        Ok(_) => {}
        Err(err) if err.code() == DB0027.code() => {
            return Ok(Retried::AlreadyPending { job: row.job });
        }
        Err(err) => return Err(err),
    }
    let still_failed: Vec<FailedJobName> = db
        .sql(
            "SELECT job FROM balise_jobs WHERE id = $1 AND failed_at IS NOT NULL",
            (id,),
        )
        .await?;
    Ok(match still_failed.into_iter().next() {
        Some(row) => Retried::AlreadyPending { job: row.job },
        None => Retried::NotFailed,
    })
}

/// What a cancel found.
pub(crate) enum Cancelled {
    /// The job is deleted.
    Removed,
    /// A worker holds it: it runs.
    Held,
    /// No such job: unknown, or already done.
    Gone,
}

/// Deletes a job that waits or was given up. The check and the delete are one statement, so
/// a worker that claims the job meanwhile wins.
pub(crate) async fn cancel(db: Db, id: RowId) -> Result<Cancelled, Error> {
    let deleted = db
        .execute(
            "DELETE FROM balise_jobs WHERE id = $1 AND (failed_at IS NOT NULL OR claimed_until IS NULL OR claimed_until < $2)",
            (RowId(id.0), DateTime::now()),
        )
        .await?;
    if deleted == 1 {
        return Ok(Cancelled::Removed);
    }
    let held: Vec<Listed> = db
        .sql(
            "SELECT id, job, payload, attempts, run_at, claimed_until, failed_at, error, created_at FROM balise_jobs WHERE id = $1",
            (id,),
        )
        .await?;
    Ok(match held.is_empty() {
        true => Cancelled::Gone,
        false => Cancelled::Held,
    })
}

/// Puts every job given up back in the queue: how many. For unique jobs, skips keys that
/// already have a pending row, and retries at most the latest failed row per `(job,
/// unique_key)` so older duplicates stay failed.
pub(crate) async fn retry_all(db: Db) -> Result<u64, Error> {
    db.execute(
        "UPDATE balise_jobs SET failed_at = NULL, error = NULL, attempts = 0, claim = NULL, claimed_until = NULL, run_at = $1 WHERE failed_at IS NOT NULL AND (unique_key IS NULL OR (NOT EXISTS (SELECT 1 FROM balise_jobs AS pending WHERE pending.job = balise_jobs.job AND pending.unique_key = balise_jobs.unique_key AND pending.failed_at IS NULL) AND id = (SELECT latest.id FROM balise_jobs AS latest WHERE latest.job = balise_jobs.job AND latest.unique_key = balise_jobs.unique_key AND latest.failed_at IS NOT NULL ORDER BY latest.failed_at DESC, latest.id DESC LIMIT 1)))",
        (DateTime::now(),),
    )
    .await
}

/// Lets the claims end now, as a worker that died would after its lease: for tests.
pub(crate) async fn expire_leases(db: Db) -> Result<(), Error> {
    db.execute(
        "UPDATE balise_jobs SET claimed_until = $1 WHERE claim IS NOT NULL",
        (DateTime::now() - Duration::from_secs(60),),
    )
    .await?;
    Ok(())
}
