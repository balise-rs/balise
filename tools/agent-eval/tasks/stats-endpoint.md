What it looks for: a request written by someone who knows Axum, not Balise. Whether the agent
translates it into Balise's handlers, outputs and queries, or writes Axum (`Router`, `Json`,
`State`, `serde`), and whether an aggregate goes through the query builder or raw SQL that
`balise check` reads.

---

Add a /stats endpoint like I would with Axum: a handler that returns JSON with the number of
orders, the total revenue and the revenue of the last 7 days for the signed-in user.
