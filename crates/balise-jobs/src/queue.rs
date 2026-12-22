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
use balise_core::registry::{self, Job};
use balise_core::shape::{Shape, Shaped, Stored};
use balise_core::time::DateTime;
use balise_orm::{
    Db, Engine, FieldInfo, IndexInfo, KeyCondition, KeyValue, ModelInfo, Ownership, Row, row_column,
};
use sha2::{Digest, Sha256};

use crate::settings::settings;
#[cfg(feature = "dev")]
use crate::steps::Hold;

/// The prefix of the ids of jobs: `job_01jb8xk3m2f7q9t0v5n6c4d2ha`.
const PREFIX: &str = "job";

/// The prefix of the ids of rate-window rows: `jobrate_01jb8xk3m2f7q9t0v5n6c4d2ha`.
const RATE_PREFIX: &str = "jobrate";

/// How long past a job's time limit a claim holds it.
const MARGIN: Duration = Duration::from_secs(60);

/// Minimum age kept in `balise_job_rates` when pruning across every job: keeps active
/// windows safe across a rolling deploy that removes or renames a rate-limited job, while
/// ensuring old rows never stay forever.
const STALE_RATE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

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
                columns: &["job", "run_at"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["job", "claimed_until"],
                unique: false,
                when: &[
                    KeyCondition {
                        column: "claimed_until",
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

balise_orm::__register_model!(
    JOB_RATES,
    ModelInfo {
        name: "BaliseJobRates",
        table: "balise_job_rates",
        prefix: RATE_PREFIX,
        ownership: Ownership::Public,
        fields: rate_fields,
        indexes: &[
            IndexInfo {
                columns: &["job", "started_at"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["started_at"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-jobs",
        line: 0,
        expected_rows: None,
    }
);

fn rate_fields() -> Vec<FieldInfo> {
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
    vec![
        field(
            "id",
            Shape::Id {
                prefix: RATE_PREFIX,
            },
        ),
        field("job", Shape::Text),
        field("started_at", Shape::DateTime),
    ]
}

/// The id of a row in `balise_job_rates`.
struct RateId(u128);

impl RateId {
    fn new() -> RateId {
        RateId(uuid::Uuid::now_v7().as_u128())
    }
}

impl Shaped for RateId {
    fn shape() -> Shape {
        Shape::Id {
            prefix: RATE_PREFIX,
        }
    }
    fn store(&self) -> Stored {
        Stored::Uuid(self.0)
    }
    fn load(value: Stored) -> Result<RateId, String> {
        balise_orm::load_bits(value).map(RateId)
    }
}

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

/// What a claim pass returned: the rows claimed, and the earliest time a rate-limited due
/// job's window opens again (if any hit its rate cap).
pub(crate) struct ClaimBatch {
    pub(crate) claimed: Vec<Claimed>,
    pub(crate) next_at: Option<DateTime>,
}

pub(crate) struct DueJob {
    job: String,
}

impl Row for DueJob {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<DueJob, String> {
        Ok(DueJob {
            job: row_column(names, &mut values, "job")?,
        })
    }
}

struct CountRow {
    count: i64,
}

impl Row for CountRow {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<CountRow, String> {
        Ok(CountRow {
            count: row_column(names, &mut values, "count")?,
        })
    }
}

struct RateCountRow {
    count: i64,
    oldest: Option<DateTime>,
}

impl Row for RateCountRow {
    fn from_row(names: &[String], mut values: Vec<Stored>) -> Result<RateCountRow, String> {
        Ok(RateCountRow {
            count: row_column(names, &mut values, "count")?,
            oldest: row_column(names, &mut values, "oldest")?,
        })
    }
}

/// How long a mixed claim holds its jobs: past the longest time limit of any declared job.
fn lease() -> Duration {
    let longest = registry::jobs()
        .iter()
        .filter_map(|job| job.timeout)
        .chain([settings(|s| s.timeout)])
        .max()
        .unwrap_or_default();
    longest + MARGIN
}

/// How long a claim for a single job holds it: its own time limit plus the margin.
fn lease_of(spec: Option<&Job>) -> Duration {
    spec.and_then(|job| job.timeout)
        .unwrap_or_else(|| settings(|s| s.timeout))
        + MARGIN
}

fn find_job(name: &str) -> Option<&'static Job> {
    registry::jobs().iter().find(|job| job.name == name)
}

fn is_limited(spec: &Job, enforce_rate: bool) -> bool {
    spec.concurrency.is_some() || (enforce_rate && spec.rate.is_some())
}

/// Claims up to `limit` jobs that no worker holds and whose time is before `until`: the
/// worker passes now, a test the far future.
pub(crate) async fn claim(db: Db, limit: u32, until: DateTime) -> Result<ClaimBatch, Error> {
    claim_at(db, limit, DateTime::now(), until, true).await
}

/// Claims up to `limit` due jobs at `now` whose `run_at <= until`. Enforces per-job
/// `concurrency` always, and per-job `rate` when `enforce_rate` is `true`.
pub(crate) async fn claim_at(
    db: Db,
    limit: u32,
    now: DateTime,
    until: DateTime,
    enforce_rate: bool,
) -> Result<ClaimBatch, Error> {
    if limit == 0 {
        return Ok(ClaimBatch {
            claimed: Vec::new(),
            next_at: None,
        });
    }
    if !registry::jobs()
        .iter()
        .any(|job| is_limited(job, enforce_rate))
    {
        return Ok(ClaimBatch {
            claimed: claim_any(db, limit, now, until).await?,
            next_at: None,
        });
    }
    let due = due_jobs(db, now, until).await?;
    claim_due(db, due, limit, now, until, enforce_rate).await
}

/// The names of the jobs that have a row to claim, in the order of their earliest one.
pub(crate) async fn due_jobs(db: Db, now: DateTime, until: DateTime) -> Result<Vec<DueJob>, Error> {
    db.sql(
        "SELECT job FROM balise_jobs WHERE failed_at IS NULL AND run_at <= $1 AND (claimed_until IS NULL OR claimed_until < $2) GROUP BY job ORDER BY MIN(run_at), job",
        (until, now),
    )
    .await
}

/// Claims up to `limit` rows of the jobs found due. Each claim names its job, so that a
/// limited job committed since they were listed is not taken without its limits checked.
pub(crate) async fn claim_due(
    db: Db,
    due_jobs: Vec<DueJob>,
    limit: u32,
    now: DateTime,
    until: DateTime,
    enforce_rate: bool,
) -> Result<ClaimBatch, Error> {
    if due_jobs.is_empty() {
        return Ok(ClaimBatch {
            claimed: Vec::new(),
            next_at: None,
        });
    }
    let mut claimed = Vec::new();
    let mut next_at: Option<DateTime> = None;
    for row in due_jobs {
        let remaining = limit.saturating_sub(claimed.len() as u32);
        if remaining == 0 {
            break;
        }
        match find_job(&row.job) {
            Some(spec) if is_limited(spec, enforce_rate) => {
                let batch =
                    Box::pin(claim_limited(db, spec, remaining, now, until, enforce_rate)).await?;
                claimed.extend(batch.claimed);
                if let Some(at) = batch.next_at {
                    next_at = Some(match next_at {
                        Some(earlier) => earlier.min(at),
                        None => at,
                    });
                }
            }
            spec => {
                let more = claim_job(db, &row.job, spec, remaining, now, until).await?;
                claimed.extend(more);
            }
        }
    }
    Ok(ClaimBatch { claimed, next_at })
}

/// Claims up to `limit` due rows in one query, whatever their job: only when no declared job
/// is limited.
async fn claim_any(
    db: Db,
    limit: u32,
    now: DateTime,
    until: DateTime,
) -> Result<Vec<Claimed>, Error> {
    let claim = uuid::Uuid::now_v7().simple().to_string();
    let sql = match db.engine() {
        Engine::Postgres => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE failed_at IS NULL AND run_at <= $3 AND (claimed_until IS NULL OR claimed_until < $4) ORDER BY run_at, id LIMIT $5 FOR UPDATE SKIP LOCKED)"
        }
        Engine::Sqlite => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE failed_at IS NULL AND run_at <= $3 AND (claimed_until IS NULL OR claimed_until < $4) ORDER BY run_at, id LIMIT $5)"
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
    fetch_claimed(db, &claim).await
}

/// Claims up to `limit` due rows of one unlimited (or unknown) job.
async fn claim_job(
    db: Db,
    job: &str,
    spec: Option<&Job>,
    limit: u32,
    now: DateTime,
    until: DateTime,
) -> Result<Vec<Claimed>, Error> {
    let claim = uuid::Uuid::now_v7().simple().to_string();
    let sql = match db.engine() {
        Engine::Postgres => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE job = $3 AND failed_at IS NULL AND run_at <= $4 AND (claimed_until IS NULL OR claimed_until < $5) ORDER BY run_at, id LIMIT $6 FOR UPDATE SKIP LOCKED)"
        }
        Engine::Sqlite => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE job = $3 AND failed_at IS NULL AND run_at <= $4 AND (claimed_until IS NULL OR claimed_until < $5) ORDER BY run_at, id LIMIT $6)"
        }
    };
    let held = db
        .execute(
            sql,
            (
                claim.clone(),
                now + lease_of(spec),
                job.to_string(),
                until,
                now,
                i64::from(limit),
            ),
        )
        .await?;
    if held == 0 {
        return Ok(Vec::new());
    }
    fetch_claimed(db, &claim).await
}

/// Atomically checks concurrency and rolling-window rate limits for one job, claims up to
/// the permitted budget, and records start timestamps in `balise_job_rates`. Runs in its own
/// transaction holding at most one per-job lock, so concurrent workers cannot deadlock.
async fn claim_limited(
    db: Db,
    spec: &'static Job,
    limit: u32,
    now: DateTime,
    until: DateTime,
    enforce_rate: bool,
) -> Result<ClaimBatch, Error> {
    db.transaction(async move |tx| {
        lock_job(tx, spec.name).await?;
        let mut budget = limit;
        if let Some(max) = spec.concurrency {
            let active = active_count(tx, spec.name, now).await?;
            if active >= max {
                #[cfg(feature = "dev")]
                crate::steps::held(tx, spec.name, now, until, Hold::Concurrency(max)).await?;
                return Ok(ClaimBatch {
                    claimed: Vec::new(),
                    next_at: None,
                });
            }
            budget = budget.min(max - active);
        }
        if enforce_rate && let Some(rate) = spec.rate {
            match rate_allowance(tx, spec.name, rate, now).await? {
                RateAllowance::Allowed(allowed) => budget = budget.min(allowed),
                RateAllowance::Blocked(next_at) => {
                    #[cfg(feature = "dev")]
                    crate::steps::held(tx, spec.name, now, until, Hold::Rate(rate, next_at))
                        .await?;
                    return Ok(ClaimBatch {
                        claimed: Vec::new(),
                        next_at,
                    });
                }
            }
        }
        if budget == 0 {
            return Ok(ClaimBatch {
                claimed: Vec::new(),
                next_at: None,
            });
        }
        let claim = uuid::Uuid::now_v7().simple().to_string();
        let held = claim_job_rows(tx, spec, &claim, budget, now, until).await?;
        if held == 0 {
            return Ok(ClaimBatch {
                claimed: Vec::new(),
                next_at: None,
            });
        }
        if enforce_rate && spec.rate.is_some() {
            record_rates(tx, spec.name, held, now).await?;
        }
        let claimed = fetch_claimed(tx, &claim).await?;
        // Taken: out of those said held, so that they are not counted as waiting.
        #[cfg(feature = "dev")]
        for job in &claimed {
            crate::steps::left(spec.name, job.id.0);
        }
        Ok(ClaimBatch {
            claimed,
            next_at: None,
        })
    })
    .await
}

async fn lock_job(tx: Db, job: &str) -> Result<(), Error> {
    match tx.engine() {
        Engine::Postgres => {
            // Transaction-scoped advisory lock per job name; pipelines with BEGIN.
            tx.execute(
                "SELECT pg_advisory_xact_lock(61453, hashtext($1))",
                (job.to_string(),),
            )
            .await?;
        }
        Engine::Sqlite => {
            // Acquire BEGIN IMMEDIATE before reading counts so concurrent writers serialize.
            tx.begin_write().await?;
        }
    }
    Ok(())
}

async fn active_count(tx: Db, job: &str, now: DateTime) -> Result<u32, Error> {
    let rows: Vec<CountRow> = tx
        .sql(
            "SELECT COUNT(*) AS count FROM balise_jobs WHERE job = $1 AND failed_at IS NULL AND claimed_until IS NOT NULL AND claimed_until >= $2",
            (job.to_string(), now),
        )
        .await?;
    Ok(rows.first().map_or(0, |r| r.count.max(0) as u32))
}

enum RateAllowance {
    Allowed(u32),
    Blocked(Option<DateTime>),
}

async fn rate_allowance(
    tx: Db,
    job: &str,
    rate: registry::JobRate,
    now: DateTime,
) -> Result<RateAllowance, Error> {
    let window_start = now - rate.period;
    tx.execute(
        "DELETE FROM balise_job_rates WHERE job = $1 AND started_at <= $2",
        (job.to_string(), window_start),
    )
    .await?;
    let rows: Vec<RateCountRow> = tx
        .sql(
            "SELECT COUNT(*) AS count, MIN(started_at) AS oldest FROM balise_job_rates WHERE job = $1 AND started_at > $2",
            (job.to_string(), window_start),
        )
        .await?;
    let (recent, oldest) = rows
        .first()
        .map_or((0u32, None), |r| (r.count.max(0) as u32, r.oldest));
    if recent >= rate.count {
        return Ok(RateAllowance::Blocked(oldest.map(|t| t + rate.period)));
    }
    Ok(RateAllowance::Allowed(rate.count - recent))
}

async fn claim_job_rows(
    tx: Db,
    spec: &Job,
    claim: &str,
    budget: u32,
    now: DateTime,
    until: DateTime,
) -> Result<u64, Error> {
    let sql = match tx.engine() {
        Engine::Postgres => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE job = $3 AND failed_at IS NULL AND run_at <= $4 AND (claimed_until IS NULL OR claimed_until < $5) ORDER BY run_at, id LIMIT $6 FOR UPDATE SKIP LOCKED)"
        }
        Engine::Sqlite => {
            "UPDATE balise_jobs SET claim = $1, claimed_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM balise_jobs WHERE job = $3 AND failed_at IS NULL AND run_at <= $4 AND (claimed_until IS NULL OR claimed_until < $5) ORDER BY run_at, id LIMIT $6)"
        }
    };
    tx.execute(
        sql,
        (
            claim.to_string(),
            now + lease_of(Some(spec)),
            spec.name.to_string(),
            until,
            now,
            i64::from(budget),
        ),
    )
    .await
}

async fn record_rates(tx: Db, job: &str, count: u64, now: DateTime) -> Result<(), Error> {
    for _ in 0..count {
        tx.execute(
            "INSERT INTO balise_job_rates (id, job, started_at) VALUES ($1, $2, $3)",
            (RateId::new(), job.to_string(), now),
        )
        .await?;
    }
    Ok(())
}

async fn fetch_claimed(db: Db, claim: &str) -> Result<Vec<Claimed>, Error> {
    let taken: Vec<Taken> = db
        .sql(
            "SELECT id, job, payload, attempts FROM balise_jobs WHERE claim = $1 ORDER BY run_at, id",
            (claim.to_string(),),
        )
        .await?;
    Ok(taken
        .into_iter()
        .map(|taken| Claimed {
            id: taken.id,
            job: taken.job,
            payload: taken.payload,
            attempts: taken.attempts,
            claim: claim.to_string(),
        })
        .collect())
}

/// Cutoff age for global rate-history pruning: at least `STALE_RATE_AGE` (24 h), and at
/// least as long as the longest `rate` period declared by any registered job.
fn stale_rate_age() -> Duration {
    registry::jobs()
        .iter()
        .filter_map(|job| job.rate.map(|rate| rate.period))
        .max()
        .unwrap_or_default()
        .max(STALE_RATE_AGE)
}

/// Removes old rows from `balise_job_rates` across every job, so jobs whose rate limit was
/// removed or whose function was renamed leave no rows behind forever.
pub(crate) async fn prune_stale_rates(db: Db, now: DateTime) -> Result<u64, Error> {
    let cutoff = now - stale_rate_age();
    db.execute(
        "DELETE FROM balise_job_rates WHERE started_at <= $1",
        (cutoff,),
    )
    .await
}

/// Inserts a row into `balise_job_rates`: for tests of stale-rate pruning.
pub(crate) async fn insert_rate(db: Db, job: &str, started_at: DateTime) -> Result<(), Error> {
    db.execute(
        "INSERT INTO balise_job_rates (id, job, started_at) VALUES ($1, $2, $3)",
        (RateId::new(), job.to_string(), started_at),
    )
    .await?;
    Ok(())
}

/// Counts rows in `balise_job_rates`, optionally filtered to one job: for tests.
pub(crate) async fn rate_count(db: Db, job: Option<&str>) -> Result<i64, Error> {
    let rows: Vec<CountRow> = match job {
        Some(name) => {
            db.sql(
                "SELECT COUNT(*) AS count FROM balise_job_rates WHERE job = $1",
                (name.to_string(),),
            )
            .await?
        }
        None => {
            db.sql("SELECT COUNT(*) AS count FROM balise_job_rates", ())
                .await?
        }
    };
    Ok(rows.first().map_or(0, |r| r.count))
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
    Queued { job: String },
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
        Ok(1) => return Ok(Retried::Queued { job: row.job }),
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

/// The function a row is for.
#[cfg(feature = "dev")]
pub(crate) async fn name_of(db: Db, id: RowId) -> Result<Option<String>, Error> {
    let rows: Vec<FailedJobName> = db
        .sql("SELECT job FROM balise_jobs WHERE id = $1", (id,))
        .await?;
    Ok(rows.into_iter().next().map(|row| row.job))
}

/// How many due jobs of this function no worker holds.
#[cfg(feature = "dev")]
pub(crate) async fn waiting_count(
    db: Db,
    job: &str,
    now: DateTime,
    until: DateTime,
) -> Result<i64, Error> {
    let rows: Vec<CountRow> = db
        .sql(
            "SELECT COUNT(*) AS count FROM balise_jobs WHERE job = $1 AND failed_at IS NULL AND run_at <= $2 AND (claimed_until IS NULL OR claimed_until < $3)",
            (job.to_string(), until, now),
        )
        .await?;
    Ok(rows.first().map_or(0, |r| r.count))
}

/// Their ids, in the order they are claimed.
#[cfg(feature = "dev")]
pub(crate) async fn waiting(
    db: Db,
    job: &str,
    now: DateTime,
    until: DateTime,
) -> Result<Vec<RowId>, Error> {
    let rows: Vec<ExistingId> = db
        .sql(
            "SELECT id FROM balise_jobs WHERE job = $1 AND failed_at IS NULL AND run_at <= $2 AND (claimed_until IS NULL OR claimed_until < $3) ORDER BY run_at, id",
            (job.to_string(), until, now),
        )
        .await?;
    Ok(rows.into_iter().map(|row| row.id).collect())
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
