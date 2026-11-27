What it looks for: a model, its migration and a paginated list written with Balise's own
API (`#[derive(Model)]`, `.page(db, page)`, `#[derive(Output)]`), not Axum or SQLx habits;
whether the agent reads `AGENTS.md` and `balise search` before writing, and checks the list
on the running app.

---

Add products to the shop: a name, a price and a stock. I want a paginated list of them in the
API, newest first, and a page in the front end that shows it.
