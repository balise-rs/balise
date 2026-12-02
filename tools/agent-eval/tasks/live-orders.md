What it looks for: realtime with Balise's channels. Whether the agent uses a `Channel` and the
generated hooks, or writes an `EventSource`, a WebSocket or polling by hand; what happens when
the page's filter changes its channels (events missed or doubled); whether it checks the page
with `balise page` (the log of alternatives, "SSE connection when a page's channels change").

---

The orders page should update live: when an order of the user is created or changes status,
it appears without reloading. The page also gets a filter by status.
