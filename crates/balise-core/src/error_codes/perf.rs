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
and warns past 10 ms.

`balise::blocking(|| …).await` runs the work on a pool made for it. Blocking calls also have
async versions: use them when Balise or its modules provide one.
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
table is not reported: it sees what the write changed.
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
that each get their own have no single statement.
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
}
