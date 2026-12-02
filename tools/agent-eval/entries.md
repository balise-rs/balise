# Open entries of the log of alternatives

Each entry: Balise's current choice (A), the alternative (B), and what a run shows of it. The
log itself is `docs/alternatives.md` in Balise's repository.

## Engine

- **Handler execution.** A: handlers run on a multi-threaded runtime, their futures must be
  `Send`. B: a runtime per core, no `Send`. Look for "future cannot be sent between threads",
  `Rc`, a guard held across an `.await`, and the turns it cost.
- **Protection against cross-site requests.** A: the server reads `Sec-Fetch-Site`, then
  `Origin`. B: a token in the session, sent by the generated client. Look for a client other
  than the generated one (curl, another server, a form of another site) refused or let
  through, and whether the agent understood why.
- **Mails captured in dev.** A: records of the dev journal, read by `balise mails`. Look for
  whether the agent found a mail it sent and followed its link.
- **CLI arguments.** A: Balise's own parser, with codes and suggestions. Look for a command
  or an option the agent got wrong, and whether the error set it right.

## Application API

- **Handler inputs.** A: typed parameters in the signature (`db: Db`, `user: User`,
  `body: Body<CreateOrder>`). B: one `ctx` object. Look for a parameter invented, missing or
  of the wrong type.
- **Extractor syntax.** A: `id: Path<OrderId>`, `id` an `OrderId` in the body. B:
  `#[path] id: OrderId`. Look for `id.0`, `.into_inner()`, or the declared type confused with
  the received one.
- **Handler names.** A: short verbs in the resource's module (`orders::create`). B:
  `create_order`. Look for names that do not follow the example, and routes the agent could
  not find again.

## Data

- **Query API.** A: closures over columns (`|o| o.quantity.gt(3)`). B: a macro of Rust
  expressions. Look for comparison operators written in a closure, methods invented, raw SQL
  where the builder had it.
- **Loading for responses.** A: driven by the `Output` (`ShopView::query()`). Look for
  whether the agent uses it, or loads relations by hand with `.with()` or a loop of queries.
- **Transactions.** A: one lazy transaction per request. B: explicit transactions only. Look
  for `db.transaction` added where the request's own was enough, or writes that should be
  atomic and are not.
- **Bounded queries on a page's ids.** A: `.unbounded(reason)` when filtering on
  `page.ids()`. Look for `.unbounded` written for such a filter, and whether it was noise.
- **Optional fields at creation.** A: `.with_<field>()`. Look for a struct literal or a
  setter invented instead.
- **Concurrent edits by people.** A: row locks (`.for_update()`) only. B: a version per row,
  `#[model(versioned)]`. Look for a stale edit the agent wanted refused and how it did it.
- **Thresholds for agent decisions.** A: a policy per kind of decision, `human` or `agent`.
  Look for a decision held for a human that was small enough to be the agent's, or the
  reverse.
- **Amounts.** A: integer minor units (`price_cents: i64`). B: `Decimal`. Look for floats,
  rounding mistakes, or an amount that needed fractions of a minor unit.
- **Rules inherited from a model.** A: an input's field of the same name as the model's has
  its rules. Look for rules written twice, or a field of the input not meant to inherit.
- **Setting a factory's fields.** A: `.set(|o| …)`. Look for fields set another way, or a
  parent that could not be given.
- **Rules and tests.** A: rules checked from the declaration. B: a test generated per rule.
  Look for a rule broken in practice that a generated test would have caught.
- **Fake values.** A: Balise's own generator. Look for values the agent wanted more
  realistic, or a kind of value missing.

## Agent experience

- **Scenarios of `balise audit`.** A: the project's tests. Look for routes no test calls,
  found by the audit or missed.
- **Hook timing.** In place: once at the end of a task, `AGENTS.md` asking for a check after
  each coherent change. Look for how often the agent ran `balise check`, and errors found
  late.
- **Hook integration.** A: `--hook` mode in the CLI. Look for the Stop hook's messages
  reaching the agent, and runs it blocked wrongly.
- **Errors of `Db` in a route's description.** A: every error the ORM can answer, on each
  route that takes `Db`. Look for noise in `introspect` the agent stumbled on, or errors it
  handled that cannot happen.
- **Calls to the API by hand in the front end.** A: `WEB0001` read by `balise check`. Look
  for a `fetch` by hand caught or missed, and false positives.
- **Where a generator writes outside a resource.** A: above the lines
  `// balise:generate …`. Look for a generation refused, or code edited around these lines.
- **SSE connection when a page's channels change.** A: closed, then opened with the new
  list. Look for events missed or doubled when a page changes what it listens to.
- **Example resource in a new project.** A: `orders`, owned by the user, one model. Look for
  a relation the agent had to invent without an example: its errors and names.
- **How `balise page` reads a page.** A: the page's script reports its text, console errors
  and calls. B: a client of the DevTools protocol. Look for a problem of a page the report
  missed (an image or a script that failed to load, an error before the script).
