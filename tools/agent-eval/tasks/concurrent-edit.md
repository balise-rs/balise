What it looks for: two people editing one row. Whether the agent reaches for `.for_update()`,
asks for a version that refuses a stale edit, or writes one of its own (a `version` column, an
`updated_at` compared by hand); whether the second edit is told, and tested
(the log of alternatives, "Concurrent edits by people").

---

The support team edits an order's status and adds a note to it. Two people of the team often
open the same order at once: one must not overwrite the other's change without knowing it.
