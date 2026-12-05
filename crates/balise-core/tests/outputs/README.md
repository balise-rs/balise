# Outputs

What Balise prints for three cases, the reference files of the tests: the real output must match them byte for byte.

| Case | What happens |
| --- | --- |
| [1-server-error](1-server-error/) | `POST /api/orders` while the database is down: a `500` |
| [2-not-found](2-not-found/) | `GET /api/orders/{id}` on another user's order: a `404`, logged on the request line only |
| [3-n-plus-one](3-n-plus-one/) | an admin dashboard that loads each order's user in a loop: a `PERF` warning |

Files: `dev.txt` is the dev terminal, `prod.jsonl` the JSON lines of test and prod, `response-*.json` the HTTP body the client receives.

## Rules these files follow

- Every error and warning: code, message, location in application code, fix, how to learn more. Never a path inside Balise or a dependency.
- In the terminal, every `fix:` line is followed by `more: balise explain CODE`. JSON has the `code` field instead.
- The request ID of an event is on its `at` line, so an event can be matched to its request when requests interleave.
- A request line reads as a sentence: `POST /api/orders → request req_7f3a2c (orders::create returned 500 in 5004 ms with 0 queries)`.
- A `5xx` is an `error` event, followed by the request line. A `4xx` is not an error of the server: no separate event; the request line carries its code, and in dev the code, message, location and fix follow it.
- One request, one line, always: method, path, status, handler, duration, queries, request ID.
- Logs may say more than the response: the server knows why a row is hidden, the client must not.

## How tests use these files

- **Renderer** (`crates/balise-core/tests/outputs.rs`): the test builds the event with its fixed values (time, request ID, duration), renders it, and compares with the file. The renderer is a pure function: the clock and ids come from the event.
- **End to end** (`crates/balise/tests/unreachable.rs`, `perf.rs`): the test runs the real case, captures the log stream, normalizes it (`<time>`, `<req>`, `<ms>`) and compares it with the file. This proves that the location points to application code, the driver error is classified (`DB0003`, not `EXT0001`), and a `4xx` produces no error event.
