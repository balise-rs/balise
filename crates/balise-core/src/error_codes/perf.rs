//! `PERF`: performance problems found while the app runs in dev.

codes! {
    PERF0001 {
        title: "N+1 queries",
        message: "N+1 queries: the same query ran {count} times in one request",
        fix: "{fix}",
        explanation: r#"
A loop that reads one row per iteration sends one query each time, one after the other:
twenty orders, twenty queries for their users. Each one waits for the database, so the
request slows down with the number of rows, and nothing can merge them afterwards.

Read the rows in one query instead:
- the rows of a relation, with the query of the rows that point to them:
  `Order::query().with(|o| o.user)`, then `order.user.loaded()` in the loop;
- rows by id, with `User::get_many(db, ids)` before the loop.

In dev, Balise fingerprints every query of a request by its SQL and its line, and reports
a query that ran at least three times from the same line with different values.
"#,
    }
    PERF0002 {
        title: "Event loop blocked",
        message: "{task} held the event loop for {duration} without yielding",
        fix: "Move the CPU-heavy or blocking work into `balise::blocking(|| …).await`, so the server keeps answering other requests.",
        explanation: r#"
Requests share a few threads that must never wait: while a handler computes or calls a
blocking function (a synchronous file read, `std::thread::sleep`, a heavy loop), the
requests on the same thread wait too. In dev, Balise times each step of a handler or a task
and warns past 10 ms. The time counted is the step's own: when the system takes the thread
off its core to run something else, as on a busy machine, only the time the step ran
counts, so other processes never make correct code slow.

A timing depends on the load of the machine, so the end-of-task hook of `balise audit`
blocks on it only when it is not an accident: the previous audit had the same finding, or,
on a first sighting, the tests that raised it, run again alone and one at a time, show it
again. A finding that does not reproduce is a note, said once. One that did not come from a
test (a request in dev) cannot be run again: only the previous audit decides. In an audit,
a finding gone with no change of the project's code is shown as not reproduced, never as
fixed. `create_many` never holds the loop for long: it builds and reads back at most a few
hundred rows between two yields, whatever the size of the batch.

`balise::blocking(|| …).await` runs the work on a pool made for it. Blocking calls also have
async versions: use them when Balise or its modules provide one. When most of the step was
spent inside Balise's own work (building or decoding rows, reading a body, or serializing a
response), Balise reports `PERF0012` instead and names the call.
"#,
    }
    PERF0003 {
        title: "Duplicate query",
        message: "Duplicate query: the same query with the same values ran {count} times in one request",
        fix: "{fix}",
        explanation: r#"
A request read the same rows twice, with nothing written to their table in between: the
second query only returns what the first one did. It often comes from two functions that
each load what they need, such as the shop of an order.

Read the rows once and pass them to what needs them. A read after a write to the same
table is not reported: it sees what the write changed. A read after a lock (`.for_update()`,
on any table) or after `db.commit()` is not reported either: it sees what changed while the
lock was not held.
"#,
    }
    PERF0004 {
        title: "Writes in a loop",
        message: "Writes in a loop: the same {write} ran {count} times in one request",
        fix: "{fix}",
        explanation: r#"
A loop that writes one row per iteration sends one statement each time. Balise has a
statement for many rows:
- `Order::create_many(db, new_orders)` inserts a `Vec` of new rows in one query;
- `Order::query().filter(…).update(db, |o| …)` and `.delete(db)` change every row a filter
  keeps.

In dev, Balise reports the same insert, update or delete run at least three times from the
same line in one request. An update is reported when every row gets the same values: rows
that each get their own have no single statement. An insert of 10 rows or more in one
statement is the fix, never part of a loop: batches of any size are not reported, however
many run. Rows inserted one at a time, or `create_many` of fewer than 10 rows per
iteration, still are: collect the rows first, then insert them all at once.
"#,
    }
    PERF0005 {
        title: "Full scan",
        message: "Full scan of `{table}` {reason}: no index serves it",
        fix: "{fix}",
        explanation: r#"
To run a query, the database reads every row of the table, because no index finds the rows
it needs. With the few rows of dev it takes nothing; with the rows of production, the query
reads them all on every request.

In dev, Balise asks the database for the plan of each new query, once, and reports the
scans of a whole table for a filter, or for a sort with a limit, as information. A filter
on an indexed column first, such as the owner of the rows, keeps the scan to these rows,
and is not reported. Add the index the fix names, or leave the query as it is when the table
stays small. A search inside text (`contains`, `starts_with`) cannot use an index.
"#,
    }
    PERF0006 {
        title: "Transaction held open",
        message: "The transaction of {what} stayed open {duration} without a query, {span}",
        fix: "Make the call before the first write, or after the commit with `db.after_commit(async move { … })`: until it ends, the transaction holds its locks, and on SQLite every other write of the application waits.",
        explanation: r#"
A request's transaction opens at its first write and ends when the handler returns. In
between, it holds the locks of what it wrote, and on SQLite, the only writer of the
database. When the handler waits for something else meanwhile, a call to another service,
a timer, a lock, every request that needs these rows waits too.

In dev, Balise reports a transaction that went more than 100 ms without a query. Make the
call before the first write, or after the commit: `db.after_commit` runs once the
transaction has committed.
"#,
    }
    PERF0007 {
        title: "No index for a query",
        message: "This query on `{table}` reads every row {reason}: no index serves it",
        fix: "{fix}",
        explanation: r#"
`balise check` reads the queries of the code, `Order::query().filter(…).order_by(…)`, against
the indexes of the models, without a database: a filter that no index starts with, a sort
with a limit that no index gives in order, or a search inside text, read every row of the
table. A filter on an indexed column first, such as the owner of the rows, keeps the read
to these rows: its sort and its search are not reported. A query kept in a variable,
`let mut orders = …;` then `orders = orders.filter(…)`, is read as it is built; a filter
added in an `if` may not run, so the query is judged without it.

What it reports depends on the size the model declares, `#[model(expected_rows = "1M")]`:
from 100k rows, a warning; below, nothing, since reading a small table costs nothing;
without a declaration, a candidate, counted on the last line of `balise check` and listed
in its JSON. Rows sorted by a column are then sorted by id: an index that gives them in
order ends with it, `#[index(created_at, id)]`.
"#,
    }
    PERF0008 {
        title: "A total counted on a large table",
        message: "`.with_total()` counts every row the filters keep, on `{table}`, declared at {rows} rows",
        fix: "Use `.with_estimated_total()`: the planner's estimate of PostgreSQL, without reading the rows; `total_estimated` tells the client it is one.",
        explanation: r#"
A count reads every row it counts: on a large table, each page would read them all. On
PostgreSQL, `.with_estimated_total()` gives the planner's estimate for the same query,
which reads no row, and sets `total_estimated` in the page. An estimate is enough for "about
1.2 million orders"; a number that must be exact counts.
"#,
    }
    PERF0009 {
        title: "Numbered pages on a large table",
        message: "`.page_numbered()` on `{table}`, declared at {rows} rows, reads every row before a distant page",
        fix: "Use `.page(db, page)`, which reads from a cursor, as fast on the last page as on the first; numbered pages are for short lists.",
        explanation: r#"
A numbered page skips the rows of the pages before it: page 5,000 reads 100,000 rows to
show 20, and counts the whole list for the number of pages. A cursor starts where the page
before ended, at the same cost on every page: a list that grows is read with `.page()`.
"#,
    }
    PERF0010 {
        title: "A request over its budget",
        message: "`{handler}` {what}, its budget is {budget} ({origin})",
        fix: "{fix}",
        explanation: r#"
Every route has a budget of database queries and of response size, deduced from its shape:
10 queries to read, 20 to write; 256 KB for an item, 1 MB for a list, nothing without a
body. Every request a test makes is checked against its route's budget, and fails past it:
there is no assertion to write, the budget lives in `budgets.toml`.

A request over its budget usually reads in a loop what one query could read: `.with()` for
the relations of the rows, `get_many` for rows by id. A route that needs more raises its
budget under its handler's name:

    ["orders::export"]
    queries = 40
    response_size = "5MB"

Lowering a budget is free. Raising one is a sensitive decision: `balise check` lists it
until it is approved, with `balise approve`, by whom `.balise/policy.toml` says.
`balise explain budgets` says more.
"#,
    }
    PERF0011 {
        title: "Queries that grow with the data",
        message: "`{handler}` ran {small} queries with the rows of the tests, {large} with the tables filled: a query runs per row",
        fix: "Read the rows the request needs in one query: `.with(…)` for the relations of the rows, `Model::get_many(db, ids)` for rows by id. The number of queries must not depend on the number of rows.",
        explanation: r#"
`balise audit --scale` runs the tests twice: on the few rows they create, then on tables
filled to their declared size, `#[model(expected_rows = "1M")]`, or to the number of rows
it is given. A request that runs more queries on the second run runs one per row it reads
somewhere: an N+1 the few rows of the tests hide, which grows with production data until
the request times out.

Load the relations with the rows, `.with(|o| o.shop)`, or read the rows by id at once,
`Shop::get_many(db, ids)`, before the loop.
"#,
    }
    PERF0012 {
        title: "Event loop held by Balise",
        message: "{task} held the event loop for {duration} inside Balise ({call})",
        fix: "This time was spent inside Balise, not your code: do not wrap the call in `balise::blocking`. If it handles many rows or a large payload, split it into smaller batches or pages; if the input is already small, it is a Balise issue to report rather than a bug in the app.",
        explanation: r#"
A step of a handler or a task held the event loop past 10 ms, and most of that step's own
time was spent inside Balise's own work—building or decoding database rows, reading a
request body or query, serializing a response, or reading JSON from another service—rather
than in application code. The location names the Balise call, or the handler when the step
ran in extraction or response serialization.

Do not wrap an async Balise call in `balise::blocking`: that pool is for synchronous
application code (`PERF0002`). When the call handles a large batch, an unbounded query or
a large payload, reduce the work per step (smaller batches, `.page(db, page)`, or
`.limit(n)`). When the input is already small, the stall is a Balise issue to report rather
than a bug in the app.

`PERF0012` is logged as a warning and listed by `balise audit`, but it never blocks the
end-of-task hook (`balise audit --hook`), confirmed or not: it is shown once as a
non-blocking note without re-running tests, so an agent is never stuck on slowness inside
Balise.
"#,
    }
}
