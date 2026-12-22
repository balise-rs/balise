//! The `jobs` module: durable background jobs, their retries and the ones given up.

codes! {
    JOB0001 {
        title: "A job failed and will run again",
        message: "The job `{job}` (`{id}`) failed (attempt {attempts} of {max}): {cause}; it runs again in {wait}",
        fix: "Nothing to fix when an outside service was down for a moment. When it fails every time, read the cause and fix the job: its writes of the failed attempt are rolled back, so it can run again as it is.",
        explanation: r#"
A job is a function with `#[balise::job]`, queued in the database with `jobs.enqueue(…)`. A
worker of the app runs it, and runs it again when it returns an error or panics: the writes
of the failed attempt are rolled back, and the job waits before its next attempt, 30 seconds
after the first, twice as long after each one, an hour at most, give or take 10 %
(`jobs.backoff`). It is tried `jobs.attempts` times in all (5 by default), or the `attempts`
of its attribute.

Because an attempt can be repeated, what a job does to a service outside the app's database
(a mail, a payment, a call that changes something there) must be safe to do twice: the job
may have done it before it failed. What it writes to the app's own database is done once, in
the transaction that also removes the job.
"#,
    }
    JOB0002 {
        title: "A job ran too long",
        message: "The job `{job}` (`{id}`) was still running after {timeout} (attempt {attempts} of {max}): it was stopped and its writes rolled back; it runs again in {wait}",
        fix: "Split the work into jobs that each end sooner, one job per step, each enqueueing the next with `jobs.enqueue(…)`; or give this job the time it needs, `#[balise::job(timeout = \"30m\")]`. Look for a call to an outside service with no timeout.",
        explanation: r#"
Each attempt of a job has a time limit: `jobs.timeout` (10 minutes by default), or the
`timeout` of its attribute. Past it, the attempt is stopped where it waits, its transaction
is rolled back, and it counts as a failed attempt: the job runs again later, until it has
used its attempts (`JOB0003`).

A job that takes minutes is usually several steps. One job per step, each enqueueing the next
in its own transaction, restarts from the step that failed and not from the start.
"#,
    }
    JOB0003 {
        title: "A job given up",
        message: "The job `{job}` (`{id}`) was given up after {attempts} attempt(s): {cause}",
        fix: "Read the cause and fix what it names, then run it again with `balise jobs retry {id}` (in dev), or `jobs.retry(&id)` from a route of the app. The job stays in `balise_jobs` with its error.",
        explanation: r#"
A job that still fails at its last attempt is not tried again. Its row stays in the table
`balise_jobs` with `failed_at` and the error of its last attempt, so that what went wrong
can be read: `balise jobs --failed` lists them, and `jobs.failed()` gives them to a route of
the app.

`balise jobs retry <id>` in dev, or `jobs.retry(&id)` in the app, puts a given-up job back in
the queue with all its attempts. A job that should stop without failing returns `Ok(())`
after recording why.
"#,
    }
    JOB0004 {
        title: "A job nobody declares",
        message: "The job `{job}` (`{id}`) is queued but no function declares it: it is given up",
        fix: "Declare the function again with `#[balise::job]` at the same module path, or, if it was renamed or moved, retry the job once the function is back: `balise jobs retry {id}`. To rename a job, let its queue drain first.",
        explanation: r#"
A queued job is stored under the module path of its function, `crate::mail::send_digest`.
When the function was renamed, moved or removed while jobs of that name were still queued,
no code can run them. They are given up at once, without attempts, and stay in `balise_jobs`.

Renaming a job function therefore takes two deploys: first stop enqueueing it and let the
queue drain, then rename.
"#,
    }
    JOB0005 {
        title: "A job payload that cannot be read",
        message: "The job `{job}` (`{id}`) was queued with a payload its function cannot read: {cause}",
        fix: "Change the payload struct in a way old payloads still read: add an `Option<…>` field rather than a required one, and leave a field in place until the queue has drained. Then `balise jobs retry {id}`.",
        explanation: r#"
The payload of a job, a struct that derives `JobArgs`, is written as JSON when the job is
queued and read when it runs, possibly after a deploy that changed the struct. A job queued
before the change may lack a field the struct now requires, or hold a value of another type.

Such a job is given up without attempts and stays in `balise_jobs`. Adding a field as an
`Option<…>` keeps old payloads readable.
"#,
    }
    JOB0006 {
        title: "A job lost its lease",
        message: "The job `{job}` (`{id}`) finished after another worker had taken it: its attempt is rolled back",
        fix: "Give the job more time, `#[balise::job(timeout = \"30m\")]`, or make it faster: an attempt that outlives its lease is run again by another worker, and only one of the two may commit.",
        explanation: r#"
A worker holds a job for a while, its lease: the job's time limit plus a margin. If the
attempt is still running after that (a process frozen, a machine stopped), another worker
takes the job and runs it again. When the first one finally ends, it finds the job taken, and
rolls back its writes: only one attempt commits.
"#,
    }
    JOB0007 {
        title: "Not a job given up",
        message: "`{id}` is not a job given up: nothing to retry",
        fix: "List the jobs given up with `balise jobs --failed`, or `jobs.failed()` in the app, and retry one of their ids.",
        explanation: r#"
Only a job that was given up (`JOB0003`) can be retried. A job still queued runs by itself,
and one that succeeded is gone from the table. To remove a job instead, see `JOB0010`.
"#,
    }
    JOB0008 {
        title: "The jobs module is not enabled",
        message: "`balise {command}` reads the job queue, and the project does not enable the `jobs` module",
        fix: "Enable it in `Cargo.toml`: `balise = { version = \"…\", features = [\"postgres\", \"jobs\"] }` (it needs a database), then declare jobs with `#[balise::job]`.",
        explanation: r#"
Durable jobs, their queue table and their worker come with the `jobs` module, a feature of the
`balise` dependency that needs a database: a project without it compiles none of it, and has
no queue for `balise jobs` to read. `balise new` enables it in every project that has a
database.
"#,
    }
    JOB0009 {
        title: "An unknown time zone for the schedules",
        message: "`jobs.timezone` is `{zone}`, which is not a time zone: {cause}",
        fix: "Write the name of a zone of the IANA database in `balise.toml`, such as `[jobs]\ntimezone = \"Europe/Paris\"`, or leave it out for `UTC`.",
        explanation: r#"
The scheduled jobs (`#[balise::job(schedule = "0 3 * * *")]`) run in the time zone of the
`jobs.timezone` setting, `UTC` by default: `0 3 * * *` is three in the morning there. Its
value is a name of the IANA time zone database, such as `Europe/Paris` or `America/New_York`,
which Balise carries: the machine needs no `tzdata`. A fixed offset (`+02:00`) is not a zone
and is refused: it would not follow the changes of summer time.

In a zone with summer time, a schedule is read like this: a time that the clock skips (`30 2`
the night the clock goes from 02:00 to 03:00) runs once, at the time the gap moves it to
(03:30); a time that the clock repeats (`30 1` the night it goes back) runs once, the first
time it happens, so a daily job never runs twice in a day. An hourly job runs every hour of the
clock, and has no run in the repeated hour's second pass.
"#,
    }
    JOB0010 {
        title: "Not a job to cancel",
        message: "`{id}` is not a job in the queue: nothing to cancel",
        fix: "List the jobs with `balise jobs`, and cancel one of their ids; in the app, store the id that `enqueue` returned and give it to `jobs.cancel(&id)`.",
        explanation: r#"
A job can be cancelled while it waits in the queue: queued, waiting for its time, waiting for
a retry, or given up (`JOB0003`). The id is not one of those: it is malformed, it never
existed, or the job already ran. A job that succeeds is deleted from the table, which keeps
nothing of it, so a job done and an unknown id look the same.
"#,
    }
    JOB0011 {
        title: "A job a worker is running",
        message: "The job `{id}` is being run by a worker: it cannot be cancelled now",
        fix: "Wait for the attempt to end, then cancel the job again if it failed and waits for a retry. To stop the effects of the attempt, make the job check that what it works on still exists, and return `Ok` early when it does not.",
        explanation: r#"
A worker holds a job while it runs it, for a lease (see `JOB0006`). Deleting the row would not
stop the attempt, which would go on with its external effects and then find its job gone, so
a cancel is refused until the attempt ends. If the worker died, the lease ends by itself and
the job can be cancelled after it.
"#,
    }
    JOB0012 {
        title: "An equal unique job is already pending",
        message: "The unique job `{job}` (`{id}`) cannot be retried: a pending run with the same payload is already in the queue",
        fix: "Let the pending run finish, or cancel it with `balise jobs cancel <id>` / `jobs.cancel(&id)` before retrying. If the pending run replaces this failed one, cancel `{id}` to remove the failed row.",
        explanation: r#"
A job declared with `#[balise::job(unique)]` allows at most one pending run per payload at a
time (queued, waiting for its time, waiting for a retry, or running). Once a run is given up
(`JOB0003`), another run with the same payload can be queued.

Retrying the given-up row while that new run is still pending would put two equal payloads in
the queue at once, so `jobs.retry(&id)` and `balise jobs retry <id>` refuse it. Wait for the
pending run to finish, or cancel the failed row if it is no longer needed.
"#,
    }
}
