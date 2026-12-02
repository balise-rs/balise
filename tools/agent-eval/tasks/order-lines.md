What it looks for: rows read for the ids of a page. Whether the agent counts the lines of the
orders a page shows in one query, `.filter(|l| l.order.is_in(page.ids()))` then grouped,
with or without `.unbounded(reason)`, or one query per order; whether it reaches for a
relation loaded with `.with(…)` instead (the log of alternatives, "Bounded queries on a
page's ids").

---

An order now has lines: each line names a product and its quantity. The list of orders shows,
for each order, how many lines it has and their total quantity.
