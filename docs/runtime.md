# Runtime performance

Status: implemented. The benchmark is `bench/runtime-bench`; its results below settle the runtime entries of the [log of alternatives](alternatives.md).

What counts is what the visitors of an app wait for: the response time of its pages and endpoints, alone and under load, then what serving them costs, throughput and memory. The time of a command or a build is measured by the compile benchmark ([compilation.md](compilation.md#benchmark)).

## Benchmark

`runtime-bench` measures the project `balise new --front react` creates (auth, mail, the `orders` resource, the front end), its migrations frozen, built by `balise build` with `build.output = "binary"`: the binary that runs in production. Its database is PostgreSQL 18, filled with the dataset `dev`, then with 1,000 or 100,000 orders made by PostgreSQL from those of the dataset, one in ten the signed-in user's.

| Scenario | Request |
| --- | --- |
| `health` | `GET /health` |
| `page`, `asset` | `GET /`, then the script it loads, compressed |
| `order_get` | `GET /api/orders/{id}`, signed in, one of 200 orders in turn |
| `orders_list` | `GET /api/orders`: the first page |
| `order_create` | `POST /api/orders`; what it creates is deleted after it, so that the volume stays the one measured |
| `order_update` | `PATCH /api/orders/{id}`: the row locked, then changed |
| `order_refused` | `POST /api/orders` that its rules refuse: `422` |
| `order_lines` | `GET /api/bench/orders/{id}`: one order, its lines and their products |
| `orders_lines` | `GET /api/bench/lines`: the user's last 20 orders, each with its lines |
| `orders_products` | `GET /api/bench/products`: the same, each line with its product |

The template has no relation: the benchmark adds to its project products and the lines of each order (`bench/runtime-bench/project/catalog/`), five lines an order among 1,000 products, and the routes above. It adds to `orders` the index its list sorts by, `(user, created_at, id)`, so that the list measures Balise rather than a sort of each order of the user: `orders_list` is not comparable with the results below, measured without it.

Each scenario is measured three ways, over HTTP/1.1 connections kept open, as a browser or a proxy keeps them:

- **Alone**: one connection, one request at a time, 1,000 of them after as many to warm up: what a visitor waits on a server with nothing else to do.
- **Under load**: 2,000 requests a second over 32 connections for 5 s, p50, p99 and p99.9. A request is counted from when it was due when the answer before it delayed it, so that slowness is not hidden (no coordinated omission), from when it was sent otherwise.
- **At most**: 32 connections sending as fast as they are answered for 3 s: the throughput.

Besides: the statements per request, counted by `pg_stat_statements`, `BEGIN` and `COMMIT` included, and the peak memory of the app.

The app, PostgreSQL and the load run on cores of their own, so that they do not measure each other: on the benchmark's machine, an i9-12900K, the app on four performance cores, PostgreSQL on the four others, the load on the efficiency cores. PostgreSQL is on the host's network: a published port adds Docker's proxy to each round trip (`order_get` alone, 0.20 against 0.14 ms).

```
runtime-bench [--project DIR] [--rows N,...] [--only SCENARIO,...] [--runs N] [--rate N]
              [--baseline FILE] [--out FILE] [--profile] [--postgres-setting NAME=VALUE]...
              [--binary FILE] [--latency MS]
```

- `--baseline` compares with the results of an earlier run, `--out` writes them.
- `--profile` says, instead of the measures, where the time of a request alone goes: what the visitor waits, what the app took, what PostgreSQL took for each statement.
- `--postgres-setting synchronous_commit=off` takes the disk's flush out of each commit, the same for each variant: on the benchmark's machine, it is 1.7 ms of the 1.9 ms of a write, and would hide what differs.
- `--binary` starts another server in place of the project's, on the same database.
- `--latency 0.5` adds 0.5 ms to each round trip between the app and PostgreSQL, as a network does: a proxy holds each answer of PostgreSQL that long. The dataset is loaded without it.

### Noise

Ten runs of one version, on 1,000 and 100,000 orders. The cores' power saving decides it: on the machine's defaults (governor `powersave`, idle states down to C10, 680 µs to wake up), the median of a request alone differs by 60 to 230 % between runs. Measured with the governor `performance` and the idle states past C1E disabled:

| Measure | Spread over ten runs |
| --- | --- |
| p50 alone | 1 to 10 % |
| p50 under load | 4 to 10 % (18 % for the list on 1,000 orders) |
| Throughput | 2 to 16 % |
| p99, p99.9 | 12 to 50 %; writes far more, with the disk's flushes |

A variant is better beyond 5 % on a median duration and 10 % on throughput, over five runs at least; p99 and p99.9 are for information.

```
echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
echo 1 | sudo tee /sys/devices/system/cpu/cpu*/cpuidle/state{2,3,4}/disable
```

Undone with `powersave` and `0`. A server in a cloud rarely sees deep idle states; neither setting is production, both make variants comparable.

## Results

On 100,000 orders, before the changes below, a median of ten runs:

| Scenario | Alone | Under load p50 / p99 | At most | Statements |
| --- | --- | --- | --- | --- |
| `page`, `health` | 0.03 ms | 0.02 / 0.05 ms | 520,000/s | 0 |
| `asset` | 0.05 ms | 0.05 / 0.08 ms | 250,000/s | 0 |
| `order_get` | 0.13 ms | 0.15 / 0.30 ms | 47,000/s | 2 |
| `order_refused` | 0.07 ms | 0.09 / 0.18 ms | 120,000/s | 1 |
| `orders_list` | 1.51 ms (0.20 on 1,000 orders) | 1.96 / 3.16 ms | 2,700/s | 2 |
| `order_create` | 1.93 ms | 2.44 / 6.6 ms | 2,900/s | 4 |
| `order_update` | 1.99 ms | 2.47 / 7.6 ms | 2,900/s | 5 |

The app holds 33 MB at most.

**Where the time goes** (`--profile`, a request alone): `order_get` is 0.13 ms for the visitor and 0.10 ms in the app, of which PostgreSQL runs its two statements in 3 µs: the rest is round trips to the database and Balise's own work. A write waits for the disk's flush. The list reads and sorts every order of its user: the template's `orders` table has an index on `user_id` only.

**Against a minimal server**: axum, tokio-postgres and a pool of 10 connections doing what the template's routes do, built for the comparison then removed. On 1,000 orders, without the flush:

| Scenario | Balise | axum |
| --- | --- | --- |
| `order_get` alone | 0.130 ms | 0.122 ms |
| `order_get` at most | 45,800/s | 51,400/s |
| `order_refused` alone | 0.074 ms | 0.067 ms |
| `order_create` alone | 0.181 ms, 4 statements | 0.162 ms, 2 statements |
| `order_update` alone | 0.240 ms | 0.240 ms |
| Peak memory | 34 MB | 23 MB |

What Balise does beyond it is under 10 µs a request; the log line of each request is about 3 % of it. Writes cost more by the two statements of their transaction.

**What changed**

| Change | Measured, on 1,000 orders without the flush |
| --- | --- |
| Statements prepared once per connection, instead of before each run: a statement cost two round trips | `order_get` alone 0.130 to 0.066 ms, at most 45,800 to 136,000/s; `order_create` alone 0.181 to 0.111 ms; `order_update` 0.240 to 0.124 ms |

**Now**, on 100,000 orders, the project with its relations and the index of its list, a median of five runs:

| Scenario | Alone | Under load p50 / p99 | At most | Statements |
| --- | --- | --- | --- | --- |
| `page`, `health` | 0.03 ms | 0.03 / 0.05 ms | 510,000/s | 0 |
| `asset` | 0.05 ms | 0.05 / 0.08 ms | 250,000/s | 0 |
| `order_get` | 0.067 ms | 0.077 / 0.16 ms | 135,000/s | 2 |
| `order_refused` | 0.050 ms | 0.059 / 0.12 ms | 195,000/s | 1 |
| `orders_list` | 0.109 ms | 0.141 / 0.24 ms | 70,000/s | 2 |
| `order_lines` | 0.118 ms | 0.139 / 0.26 ms | 59,000/s | 4 |
| `orders_lines` | 0.245 ms | 0.334 / 0.49 ms | 26,000/s | 3 |
| `orders_products` | 0.396 ms | 0.541 / 0.77 ms | 16,000/s | 4 |
| `order_create` | 1.84 ms | 2.45 / 7.0 ms | 2,900/s | 4 |
| `order_update` | 1.85 ms | 2.44 / 6.4 ms | 2,900/s | 5 |

On 1,000 orders, the same within 3 %. A write still waits for the disk's flush: 1.7 ms of its 1.84. The app holds 36 MB at most.

**Leads measured**

| Lead | Measured | Outcome |
| --- | --- | --- |
| `BEGIN` sent with the first statement | 1 to 3 % on writes, within the noise; with `--latency 0.5` (a round trip of 0.7 ms through the proxy), on 1,000 orders without the flush, `order_create` alone 2.90 to 2.32 ms, at most 3,600 to 4,700/s, `order_update` 3.61 to 2.99 ms, 2,900 to 3,600/s, `order_get` unchanged | kept 2026-11-30 ([alternatives](alternatives.md)) |
| No session read (an upper bound for sessions kept in cookies) | `order_get` alone 0.066 to 0.052 ms, at most +38 %; `order_refused` −28 % | A settled 2026-12-04: sessions in cookies save the read only if a revocation may wait; C, a short in-memory cache of each lookup, is #16 ([alternatives](alternatives.md)) |
| Session read kept in memory for `session.cache` (10 s), against `BALISE_SESSION_CACHE=0`, 1,000 orders without the flush, three alternating pairs of seven runs on a machine left on `powersave` and busy with other builds | statements of `order_get` 2 to 1 (the session read gone); `order_get` alone 0.072 to 0.059 ms (−18 %), at most 108,000 to 157,000/s (+45 %), the median of three medians. The spread of each (60 to 330 % between runs) is far beyond the noise bound above: the direction agrees with the upper bound (0.052 ms, +38 %) | C in place 2026-12-05 (#16, [alternatives](alternatives.md)); settled 2026-12-05 by review: the read is gone, and the gain is in the range of the upper bound |
| glibc with its own allocator | latency 3 to 10 % better, throughput 12 to 19 % worse on two scenarios, memory −20 % | A kept |
| glibc with mimalloc | latency 6 to 15 % better, throughput 1 to 10 % better, memory +5 % | not kept: a few µs, against a binary that no longer starts on every Linux ([alternatives](alternatives.md)) |

## Relations

On the project with its relations, five runs. Each relation is loaded by one more query, `IN (…)` of the ids the rows before it gave:

| Scenario | Alone, 1k / 100k orders | At most | Statements |
| --- | --- | --- | --- |
| `order_lines` | 0.118 / 0.116 ms | 59,000/s | 4 |
| `orders_lines`, 20 orders and 100 lines | 0.224 / 0.240 ms | 27,000 to 30,000/s | 3 |
| `orders_products`, and 95 products | 0.367 / 0.381 ms | 16,000 to 18,000/s | 4 |

PostgreSQL runs the statements of `orders_products` in 0.09 ms of its 0.33 ms in the app: the rest is three round trips and Balise reading 215 rows and writing their JSON.

**Join or `IN (…)`, keys, columns**: what Balise's choices cost on the database's side, measured with tokio-postgres alone on the same schema and data, built for the comparison then removed; each form prepared once, five runs, 100,000 orders:

| Form | Alone | At most |
| --- | --- | --- |
| The page of 20 orders, then its lines with `IN (…)` | 0.118 ms | 41,000/s |
| The same with `= ANY($1)`, one parameter, an array | 0.116 ms | 42,000/s |
| One query, the lines joined (`LEFT JOIN LATERAL`) | 0.170 ms | 26,000/s |
| The page, its lines, their products: three queries | 0.175 ms | 28,000/s |
| One query, lines and products joined | 0.316 ms | 13,000/s |
| The same with 10 products shared by the lines: three queries / one | 0.135 / 0.275 ms | 38,000 / 15,000/s |
| The page, its 9 columns / the 3 a view reads | 0.037 / 0.032 ms | 143,000 / 173,000/s |

A join sends the columns of the row it joins with each row joined to it, and PostgreSQL works more for it: the throughput of the database, which the instances of an app share, falls by 38 to 60 %. It saves a round trip for each relation: on this machine one costs 15 µs, on a network 100 to 500 µs, so that a visitor alone waits less with a join once a round trip passes 50 to 70 µs. On 1,000 orders, the gaps are a third of these.

`= ANY($1)` keeps one statement whatever the number of ids, where `IN (…)` makes one for each number; in Balise, it was 11 to 27 % slower on 1,000 orders, within 5 % on 100,000, against the same within 3 % here: not kept, the cause not found. The lists of `IN (…)` are padded to the power of two above them instead, the last id repeated: 14 statements at most for a relation, where the cache of a connection holds 256 and is emptied when full. On the three scenarios, which never fill it, the padding is within 4 % on medians and 5 % in throughput: within the noise.

| Keys | UUIDv7 | Integers (`bigint`) |
| --- | --- | --- |
| Reading an order by id, creating one | 0.016, 0.020 ms | 0.017, 0.019 ms |
| A page and its lines; and their products | 0.118; 0.175 ms | 0.112; 0.172 ms |
| Tables `orders`, `order_lines` | 13.4, 46.5 MB | 11.7, 34.1 MB |
| Primary keys of `orders`, `order_lines`; the index `(user_id, created_at, id)` | 3.2, 15.8; 5.9 MB | 2.3, 11.3; 4.1 MB |

Integers are 0 to 5 % faster, 3 to 8 % in throughput, within the noise; the tables and their indexes are 13 to 30 % smaller.

## Other entries

Each measured as a variant of the same project, five runs on 1,000 and 100,000 orders, without the flush, then removed.

**Row-level security** (the [log of alternatives](alternatives.md)): the app on a role that is not a superuser, a policy on `orders` (`user_id = current_setting(…)::uuid`) and one on `order_lines` through its order (`EXISTS (SELECT 1 FROM orders …)`), the user given to the role in advance: what a request would say on its own, a statement more, is not counted.

| Scenario | Alone | At most |
| --- | --- | --- |
| `order_get`, `order_create`, `order_update` | +2 to +5 % | −2 to −8 % |
| `orders_list` | +6 to +25 % | −10 to −28 % |
| `order_lines` | +7 to +9 % | −12 to −13 % |
| `orders_lines`, `orders_products` | +26 to +133 % | −30 to −62 % |

The policy through a relation runs its `EXISTS` for each line: the query of the lines took 2 to 20 times as long in PostgreSQL, as the plan went.

**Rules inherited from a model**: an input of four fields checked by the rules its model registers, read by field name, against the same checks called directly: 56 ns against 34, out of 113 µs for a creation.

**Filling an audit at scale**: a million orders and 10,000 users fill in 11.6 s, 2.5 s of them the app's, making the rows. Written by tokio-postgres alone, the same rows, a primary key, a foreign key and its index:

| Form | A million rows |
| --- | --- |
| `INSERT` of 1,000 rows, `ON CONFLICT DO NOTHING RETURNING id`, as the fill | 10.1 s |
| `COPY` into the table, by 100,000 rows | 5.9 s |
| `COPY` into a temporary table, then `INSERT … SELECT … ON CONFLICT DO NOTHING RETURNING id` | 7.6 s |

`COPY` alone stops at a unique key taken and returns no id; the form that does both saves 2.5 s, once for a template.

**Connection pool**: deadpool in place of Balise's pool, the rest of Balise unchanged, each connection opened and checked the same way:

| | Balise | deadpool |
| --- | --- | --- |
| Alone | 0.066 to 0.420 ms | 4 to 10 % slower |
| Under load, p50 | 0.075 to 0.572 ms | 3 to 15 % slower |
| At most, 32 connections for a pool of 10 | 14,000 to 136,000/s | the same, within 3 % but `order_lines` on 100,000 orders, −10 % |
| The app's connections killed four times in 5 s at 2,000 requests a second | 2 requests failed of 10,000, none after | 3 to 4 |

A request on a connection killed fails with `DB0018`, the next ones take another: the same with both pools, the errors written by Balise.

**Multipart**: Balise's parser against multer, each reading parts and their content, built for the comparison then removed; a body given by chunks of 16 or 64 KB, as a connection gives it, a median of seven:

| Body | Balise | multer |
| --- | --- | --- |
| A file of 50 MB | 17 ms, 2.9 GB/s | 20 ms, 2.5 GB/s |
| A file of 1 MB | 0.29 ms | 0.06 ms |
| 50 MB made of `\r\n--` and most of the boundary | 36 ms, 1.4 GB/s | 20 ms, 2.5 GB/s |
| 10,000 text fields | 2.4 ms (10.6 ms with chunks of 64 KB, before reading at an offset) | 3.7 ms |

Both read faster than a network of 10 Gb/s brings a body. Of 200,000 bodies damaged in one to three places, both read 54,347 the same and refuse 118,923; the others break RFC 7578: Balise refuses a part without a name or that is not `form-data`, multer refuses headers that are not ASCII. A part with two `Content-Disposition` was read by its last, by multer by its first: what a proxy in front reads one way and the app another, now refused.
