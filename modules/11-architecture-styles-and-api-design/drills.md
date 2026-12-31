# Module 11 drills: architecture styles and API design

Pencil, paper, a calculator and (for D-section SQL) `psql`. Each drill has a worked answer; commit to yours **before** opening it. Every number was computed twice (by hand and in a shell). Latency and price figures marked "assumption" are inputs, not facts about any vendor; the point is the method. Section references are to `README.md`. Do section A on days 1-2, B on days 3-4, C on days 5-6, D on day 7, E on day 8.

## A. Pricing a boundary

### Drill A1. Cost of splitting a page

A product page needs 12 internal lookups. In a monolith each is an in-process call of 80 ns. After extraction each is a sequential HTTP call: assume 0.5 ms network round trip within an AZ plus 0.2 ms of serialization and parsing, and the same server-side work. (a) Added latency per page. (b) Added latency if the 12 calls can be made concurrently (assume the slowest one costs the same 0.7 ms plus 0.3 ms of fan-out overhead). (c) What does a batch endpoint `POST /lookups:batchGet` change?

<details><summary>Answer</summary>

(a) 12 x 0.7 ms = **8.4 ms** added (the in-process cost, 12 x 80 ns = about 1 us, is negligible). That is before queueing and the tail.
(b) Concurrent: 0.7 + 0.3 = **1.0 ms** of added latency, but the request now has 12 chances to be slow (drill A3) and 12x the connection and CPU cost.
(c) One round trip carrying 12 keys: about 0.7 ms plus the extra payload (well under 0.1 ms). The lesson (section 13, "chatty services"): coarser APIs and batch endpoints beat optimizing the protocol.
</details>

### Drill A2. Serial availability

A request needs five services in series, each 99.9% available. (a) End-to-end availability and monthly downtime. (b) The same request through a monolith that is 99.9% available (one deploy unit, one database). (c) You add a sixth, 99.95%, hard dependency. (d) Which design change recovers most?

<details><summary>Answer</summary>

(a) 0.999^5 = 0.99501 = **99.50%**; downtime = 0.00499 x 43,200 min = **215.6 min (3.6 h)** per 30 days.
(b) **99.9%** = 43.2 min per month. The monolith has one failure domain; the five-hop chain spends availability on each hop.
(c) 0.99501 x 0.9995 = 0.99451 = **99.45%** (about 238 min per month).
(d) Turn hard dependencies into soft ones: local read models, caches with stale-if-error, async paths. Moving two of the five off the critical path restores 0.999^3 = 99.7%. Adding replicas of the services does not help unless failures are independent, and the common-mode part (a bad deploy, a shared database) is exactly what chains share (module 10).
</details>

### Drill A3. Tail amplification

A request fans out to n backends in parallel and waits for all. Each call exceeds its own p99 with probability 1%. (a) Probability that the request exceeds a single backend's p99 for n = 10, 30, 100. (b) If each backend's p99.9 is the number you care about, the n = 30 probability. (c) Hedging a call after its p95 adds what load?

<details><summary>Answer</summary>

(a) 1 - 0.99^n: n = 10: **9.6%**; n = 30: **26.0%**; n = 100: **63.4%**.
(b) 1 - 0.999^30 = **2.96%** (so a fan-out of 30 turns the backends' p99.9 into your p97).
(c) About **5%** extra requests, gated by a retry budget; under overload hedging is retrying (module 10).
</details>

### Drill A4. Retry amplification across layers

Gateway, service, and database client each retry 2 times (3 attempts). (a) Worst-case attempts at the database for one user request when the database is down. (b) With retries only at the gateway, 2 retries. (c) With a 10% retry budget at each of the three layers. (d) Why does a mesh sidecar change the answer?

<details><summary>Answer</summary>

(a) 3 x 3 x 3 = **27**. (b) **3**. (c) 1.1^3 = **1.331** (worst case). (d) Mesh retries are another layer: if the sidecar retries 2 times and the application retries 2 times, the effective multiplier is 3 x 3 = 9 per hop. Inventory where retries happen (section 2 and 8) and set exactly one owner.
</details>

### Drill A5. Queueing at a new hop

You add a service whose service time is 10 ms (exponential), one worker. (a) Mean wait in queue and mean time in system at utilization 0.8. (b) Same at 0.9. (c) p99 of time in system at 0.8, using the M/M/1 sojourn-time distribution (exponential with mean `s / (1 - rho)`). (d) What do you conclude about running a new hop at 90%?

<details><summary>Answer</summary>

Wait = rho/(1-rho) x s; sojourn W = s/(1-rho).

(a) rho = 0.8: wait = 4 x 10 = **40 ms**, W = **50 ms** (5x the service time).
(b) rho = 0.9: wait = 9 x 10 = **90 ms**, W = **100 ms**.
(c) p99 = ln(100) x W = 4.605 x 50 = **230 ms** (at 0.9: 460 ms).
(d) Latency doubles for a 12.5% increase in load. Size the new service for 50-60% utilization at peak, with a concurrency limit; verify with `sdm sim queue --arrival-rate 80 --service-rate 100 --servers 1 --service-dist exp --duration 600s` and its 90 equivalent.
</details>

### Drill A6. Cross-AZ bill

A mesh of services handles 2,000 requests/s. Each request triggers 6 internal calls of about 5 KB (request plus response). Pods are spread evenly over 3 AZs with random routing. Assume (assumption) $0.01 per GB in each direction. (a) Internal traffic per day. (b) Fraction that crosses an AZ and its monthly cost. (c) What does zone-aware routing change?

<details><summary>Answer</summary>

(a) 2,000 x 6 x 5 KB = 60 MB/s = 60e6 x 86,400 = 5.184e12 B = **5,184 GB/day**.
(b) With three AZs and random routing, 2/3 of calls cross: 3,456 GB/day. Billed in both directions: 3,456 x $0.02 = **$69/day**, about **$2,070/month**. A chatty mesh can cost more in transfer than in compute.
(c) Prefer same-AZ endpoints; if 90% of calls stay local, the crossing share falls to 10% and the bill to about $310/month, at the cost of uneven load when an AZ is smaller and a fail-over path to other AZs (and N-1 headroom, module 10).
</details>

### Drill A7. Serverless versus provisioned

Assumptions (hypothetical prices): a function costs $0.20 per million invocations plus $0.0000166667 per GB-second; each invocation runs 100 ms at 0.5 GB. An always-on instance costs $70 per month and can serve 300 req/s. (a) Cost per request on serverless. (b) The monthly request count at which they break even, and the average rps. (c) What utilization of the instance is that, and what does it mean?

<details><summary>Answer</summary>

(a) Compute: 0.1 s x 0.5 GB = 0.05 GB-s x $0.0000166667 = $8.33e-7; request fee $2.0e-7; total **$1.033e-6 per request**.
(b) $70 / 1.033e-6 = **67.7 million requests/month**, which is 67.7e6 / 2,592,000 s = **26 req/s** average.
(c) 26 / 300 = **8.7%** of the instance's capacity. Below about 9% average utilization serverless is cheaper on this price list; above it, provisioned wins, unless you must also pay for N-1 redundancy (at least two instances, so the break-even moves to about 52 req/s). Cold starts and the 9% figure's sensitivity to duration and memory belong in your ADR; Lab 12 repeats this with measured numbers.
</details>

## B. Boundaries, teams and styles

### Drill B1. Communication paths

Count pairwise communication paths for 6, 12, 30 and 60 engineers. Then: 30 engineers organized as 5 teams of 6, where teams interact only through contracts.

<details><summary>Answer</summary>

n(n-1)/2: 6 -> **15**; 12 -> **66**; 30 -> **435**; 60 -> **1,770**.
Five teams of 6: within teams 5 x 15 = 75 paths; between teams at most C(5,2) = **10** team-to-team contracts instead of 360 cross-team person pairs (435 - 75). Boundaries reduce coordination only if teams own what they build (Conway's law); three services owned by one team are one system with three repos.
</details>

### Drill B2. Pick a style

For each case choose the style and justify with one number or fact: (1) 6 engineers, one product, needs ACID checkout; (2) 40 engineers, billing deploys weekly and catalog hourly, distinct scaling profiles; (3) image thumbnails, spiky 0-5,000 req/s, idle at night; (4) a team where three "services" share one Postgres and always deploy together; (5) a read-heavy dashboard on top of an order system with a 100:1 read:write ratio.

<details><summary>Answer</summary>

1. **Modular monolith.** One transaction for checkout; with 6 engineers the platform overhead of services exceeds the autonomy gain (rule of thumb: below roughly 20-30 engineers, approximate). Enforce boundaries with schemas and roles.
2. **Services (or a modular monolith with independent deploy slices)** split at the deploy-frequency boundary: independent deployability is the property you need, and teams are large enough (40) to own services.
3. **Serverless functions** plus object storage events: scale-to-zero and spiky load match the pricing model (drill A7); stateless, short.
4. **A distributed monolith.** Merge them (or give each its own database and replace synchronous chains). Do not add more services.
5. **CQRS-style read model** (a denormalized projection fed by events or CDC) for the dashboard, with the order system as the write side; accept eventual consistency and publish the staleness bound. Not worth it if reads are served by a replica within the freshness requirement.
</details>

### Drill B3. Cut the boundary

A monolith has users, catalog, orders, payments, notifications. The commit history shows: 62% of commits touch orders and payments together; catalog changes alone make up 25%; notifications changes never co-occur with others. Which candidate services would you extract first and last, and which cut would you refuse?

<details><summary>Answer</summary>

* **First:** notifications (no co-change, asynchronous by nature, tolerates delay, low risk of a distributed transaction).
* **Second:** catalog (independent change stream, read-heavy, scales separately, orders keep a price snapshot).
* **Last or never:** orders and payments as separate services; they co-change in 62% of commits, so a boundary between them would turn most changes into cross-service releases and need a saga for what is today one transaction. Keep them in one module (maybe one service) and make the payment-provider call an adapter behind a port.
* **Refuse:** a cut that gives two services a shared table. Data ownership is the test: every table has one owner and cross-boundary references are IDs only (section 4.3).
Evidence beats intuition: coupling is measured by co-change, not by nouns.
</details>

### Drill B4. Diagnose

List five observations that say "distributed monolith" and the cheapest cure.

<details><summary>Answer</summary>

Any five of: deploys need a required order; changes routinely span 3+ repos; services share a database or a "common" domain library; a synchronous chain of depth 4+ on the main user flow; one service's outage takes the others down; integration tests need everything running; nobody can name the owner of a table. Cheapest cure: **merge** the services that always change together (and own the merged part with one team), then re-cut along data ownership. Adding a mesh or more tooling treats the symptom.
</details>

## C. API design under load and failure

### Drill C1. Offset cost and duplicates

`orders` has 20 million rows, `page_size = 50`. (a) How many index entries does `OFFSET` have to skip for page 400,000? (b) Roughly how many levels does a B-tree with fanout 300 have for 20 M rows, and what does a keyset seek cost? (c) A user reads page 2 (rows 51-100). Before they request page 3, 7 new rows sort ahead of row 100. What does the next offset page contain? (d) State the rule for keyset stability.

<details><summary>Answer</summary>

(a) Offset = (400,000 - 1) x 50 = **19,999,950** entries skipped, then 50 returned: cost O(offset + n). At an assumed 5 million index entries per second (assumption; measure it) that is about 4 s; lab 8 measures the real number.
(b) log_300(20,000,000) = about 2.95, so **3-4 levels**; a keyset seek descends once and reads 50 entries sequentially: O(log N + n), a few milliseconds regardless of depth.
(c) Offset page 3 is rows 101-150 **after the insert**, which now contains the last 7 rows of what the user already saw: **7 duplicates** (if 7 rows were deleted instead, 7 rows are skipped).
(d) The sort key must be total, unique and immutable: `(created_at, id)` with a matching composite index. Rows inserted behind the cursor are not shown (usually correct); none are repeated.
</details>

### Drill C2. Write the keyset query

Order history, newest first, ordered by `(created_at DESC, id DESC)`. The last row of the previous page had `created_at = '2025-03-01 10:00:00+00'` and `id = 9120`. Write the next-page query for page size 50 (return 51 rows). Then write it for the mixed order `created_at DESC, id ASC`.

<details><summary>Answer</summary>

```sql
SELECT id, user_id, created_at, total_cents
FROM orders
WHERE user_id = $1
  AND (created_at, id) < ('2025-03-01 10:00:00+00', 9120)
ORDER BY created_at DESC, id DESC
LIMIT 51;            -- 51st row only tells you whether another page exists
-- index: (user_id, created_at DESC, id DESC)
```

Mixed order cannot use the row-value shortcut:

```sql
WHERE user_id = $1
  AND (created_at < '2025-03-01 10:00:00+00'
       OR (created_at = '2025-03-01 10:00:00+00' AND id > 9120))
ORDER BY created_at DESC, id ASC
LIMIT 51;            -- index: (user_id, created_at DESC, id ASC)
```

Without the `id` tiebreaker, rows sharing a `created_at` across a page boundary are skipped or repeated. Wrap the values in an opaque token with a version byte, filter hash and checksum.
</details>

### Drill C3. Idempotency state machine

A payment endpoint stores `(tenant, key) -> {state, fingerprint, response}`. Give the response for each event, in order, for key `K` with body `B1` unless stated: (1) first request, PSP takes 1 s; (2) the same request 0.3 s later; (3) after completion, the same request again; (4) the same key with body `B2`; (5) a new key with body `B1` for an already paid order; (6) the first request crashes the server after the PSP call but before recording `done`; what is needed to avoid a duplicate charge on retry?

<details><summary>Answer</summary>

1. Executes; returns 201 with the payment and stores the response with the effect in one transaction.
2. State `in_flight`: **409** `request_in_flight` with `Retry-After`.
3. State `done`, same fingerprint: **replay** the stored 201 byte for byte (`Idempotent-Replay: true`).
4. Same key, different fingerprint: **422** `idempotency_key_reuse` (a client bug).
5. Different key: the business rule fires: **409** `order_already_paid`. Idempotency keys protect retries, not business invariants.
6. The key is stuck `in_flight`. You need a lease (an `in_flight` older than the lease is reclaimable) and a **downstream key** derived from `K` so that the PSP dedupes the repeated charge; otherwise a reconciliation job against the PSP. Without these the retry double-charges.
</details>

### Drill C4. Classify the changes

For each change to a JSON API consumed by clients you do not control, mark: backward compatible (new server reads old data/requests), forward compatible (old clients read new data), both, or breaking, and name the failing client where relevant. (1) Add optional response field `discount`. (2) Add required request field `currency`. (3) Add enum value `"refunded"` to `status`. (4) Rename `total` to `total_cents`. (5) Change default sort of `GET /orders` from oldest to newest. (6) Loosen a validation (accept 200 items instead of 100). (7) Change `price` from number of dollars to integer cents, same name. (8) Make a previously always-present field sometimes absent.

<details><summary>Answer</summary>

1. **Both**, provided clients are tolerant readers (ignore unknown fields). A strict-schema client would break; say so in the contract.
2. **Breaking** for old clients that do not send it (they now get 400/422). Make it optional with a default first.
3. **Breaking for exhaustive matches** on the response (the new value crashes a client with `match` on the old set). Document "status is an open enum" from v1; otherwise treat it as breaking.
4. **Breaking** both ways: old clients read `total` (missing), new clients on old servers read `total_cents` (missing). Expand and contract: serve both, deprecate, remove after the window.
5. **Breaking** behavior change (clients assumed order; a pagination consumer seeing different pages). Schema diffs will not catch it; contract tests do.
6. **Backward compatible** (old requests still valid); forward compatibility fails only if old servers receive 200 items (a new client against an old server gets rejected).
7. **Breaking** and worst kind: same shape, different meaning; silent mis-pricing by 100x. Use a new field name.
8. **Breaking** for clients that assumed presence (null/absent crash). Document optionality from v1.
</details>

### Drill C5. Protobuf compatibility

Mark each safe (S) or unsafe (U) and give the reason: (a) add `string note = 9;`; (b) delete field 4 without `reserved`, later add a new field numbered 4 with another meaning; (c) rename `user_id` to `uid` keeping number 2; (d) change `int32 count = 3;` to `int64 count = 3;`; (e) change `int32 delta = 5;` to `sint32 delta = 5;`; (f) add an enum value to a proto3 enum; (g) change field number 6 to 7; (h) use number 19500.

<details><summary>Answer</summary>

(a) **S**: new number, old readers ignore it (unknown fields are preserved by modern runtimes). (b) **U**: reusing a number makes old data decode into the wrong field; `reserved 4;` and `reserved "name";` instead. (c) **S** on the wire (names are not on the wire); JSON mappings and generated code change, so it is a source break for some consumers. (d) **S** on the wire (both varint) but values above 2^31 truncate on old readers: widen only when old readers will not see big values. (e) **U**: `sint32` uses zigzag encoding, so values decode differently. (f) **S** if consumers handle unknown enum values (proto3 enums are open and keep the integer). (g) **U**: the number is the identity. (h) **U**: 19000-19999 are reserved by the implementation. Enforce with a breaking-change detector in CI (for example `buf breaking`).
</details>

### Drill C6. Rate-limit arithmetic

A token bucket allows 50 req/s sustained with burst 100. (a) A client sends 300 req/s for 20 s starting with a full bucket. How many succeed and what fraction of 6,000? (b) A fixed-window limiter of 100 per minute: what burst can pass across a window boundary? (c) A gateway has 4 instances each with a local bucket of burst 100; worst-case overshoot of the global burst? (d) Which header tells a good client when to come back?

<details><summary>Answer</summary>

(a) Allowed = initial 100 + refill 50 x 20 = **1,100** of 6,000 = **18.3%**; the rest (4,900) get 429.
(b) **200** requests within about 2 seconds (100 at the end of one window, 100 at the start of the next): fixed windows permit 2x the burst at edges.
(c) Up to 4 x 100 = **400** burst globally if each instance's bucket is full (approximately instances x burst), unless you reconcile through shared state at the cost of a hop.
(d) `Retry-After` on the 429 (and `RateLimit-*` fields if you adopt the draft). Distinguish 429 (this client is over its limit) from 503 (the service is overloaded).
</details>

### Drill C7. Lost update

Two clients read order `ord_1` at version 3. Client X sets the shipping address, Client Y cancels. Both then write. Show the HTTP exchange with `ETag` and `If-Match` and the outcome.

<details><summary>Answer</summary>

```
GET /orders/ord_1                     -> 200  ETag: "v3"
(X) POST /orders/ord_1:update  If-Match: "v3"  -> 200  ETag: "v4"
(Y) POST /orders/ord_1:cancel  If-Match: "v3"  -> 412 Precondition Failed (stored version is v4)
(Y) GET /orders/ord_1 -> 200 ETag: "v4"; Y re-decides, then retries with If-Match: "v4"
```

This is `UPDATE ... WHERE version = 3` in HTTP form: no server-side locks, no lost update. Require it with 428 on resources where lost updates matter. ETags must be identical across instances (derive them from a version column, not a process timestamp), otherwise caching silently breaks.
</details>

### Drill C8. Bulk partial failure

`POST /products:batchCreate` receives 1,000 items; 3 violate the unique `sku` constraint and 1 is malformed. Compare the three designs for the response, and say which you would choose and why.

<details><summary>Answer</summary>

* **All-or-nothing:** one transaction, 4xx for the whole batch; simple, but one bad row blocks 996 good ones, so clients must repair and resend the whole thing.
* **Per-item results:** 200 with `results[i] = {status, id | code}`: 996 x 201, 3 x 409, 1 x 422. The client handles mixed outcomes; each item needs idempotency (natural key `sku`, or per-item keys) so that a retry of the whole batch does not duplicate the successes.
* **Asynchronous:** accept as a long-running operation, report per-item results later.
For bulk data loading choose **per-item results** with a size cap (1,000 items or 5 MB), a documented order, and natural-key idempotency; it is what the project uses.
</details>

## D. Migration and decisions

### Drill D1. Strangler readiness

You shadow `GET /orders/{id}` traffic to the new service and compare responses. (a) You need to be 95% confident that the unexplained diff rate is below 0.01%. How many consecutive diff-free requests do you need (rule of three)? (b) At 400 req/s of shadowed traffic, how long? (c) Why can you not shadow `POST /payments` the same way?

<details><summary>Answer</summary>

(a) With zero observed events in n trials, the 95% upper bound on the rate is about 3/n. 3/n <= 0.0001 gives n >= **30,000** diff-free requests.
(b) 30,000 / 400 = **75 s**. In practice run for longer and across a diurnal cycle or a representative mix; the statistic assumes independent, representative requests.
(c) A shadowed write has side effects (a second charge). Shadow writes must go to a sandbox or be a dry run; otherwise use a percentage split with an instant-rollback router.
</details>

### Drill D2. Plan a rollback

You are extracting `billing` into its own service, with a percentage split at a facade. At 10% traffic the new service writes `payments` rows to its own database. Describe what you must have decided **before** moving from 10% to 25%, using "how do we go back in under 10 minutes, and what happens to data written meanwhile?".

<details><summary>Answer</summary>

* A router flag that returns traffic to the old path instantly (tested; time it).
* The **data written during coexistence** must be readable after rollback: either the new service is the owner and the old code calls it (so rolling back traffic does not split data), or CDC copies new rows to the old store; dual write by the application is not acceptable (partial failures diverge).
* Verification: row counts and `sdm util checksum` over the migrated range before and after.
* Idempotency keys must travel with the requests so that a retry that lands on the other path does not double charge.
* A reconciliation query (paid orders versus succeeded payments) that you run after each step.
If any item is "we cannot", the step needs more staging.
</details>

### Drill D3. Write an ADR

Write ADR-003 in 10 lines for: "payments confirm orders synchronously or via an event?" for the 6-engineer marketplace.

<details><summary>Answer</summary>

One acceptable answer; yours needs the same fields and a rejected alternative.

* **Title:** ADR-003 Synchronous payment confirmation. **Status:** accepted.
* **Context:** about 5 payments/s peak (assumption), PSP p99 80 ms, 6 engineers, one team owns orders and billing; users expect an immediate "paid" answer; at-least-once events would add an outbox, a consumer, a dedupe table and a status API.
* **Decision:** the payment endpoint calls the PSP inside a 1,500 ms deadline, behind a bulkhead of 20 and a breaker, and marks the order paid in the same database transaction as the payment row; idempotency key stored in the same transaction.
* **Consequences:** payments fail fast with 503 and `Retry-After` when the PSP is down; no eventual consistency between orders and billing; if billing is extracted later the confirmation becomes an event and this ADR is superseded.
* **Rejected:** (1) event-driven confirmation: more moving parts than the load justifies, user waits anyway; (2) two-phase commit across orders and billing: needs a coordinator and blocks on failure; (3) fire-and-forget charge: no outcome for the client.
</details>

### Drill D4. Tenant isolation

A pool-model SaaS API stores `tenant_id` on every table. (a) Write the Postgres row-level security policy that forbids cross-tenant reads for table `orders`. (b) Name two other defences against a noisy tenant. (c) Name the test that must exist.

<details><summary>Answer</summary>

(a)
```sql
ALTER TABLE orders ENABLE ROW LEVEL SECURITY;
ALTER TABLE orders FORCE ROW LEVEL SECURITY;      -- applies to the table owner too
CREATE POLICY tenant_isolation ON orders
  USING (tenant_id = current_setting('app.tenant_id')::bigint);
-- the application sets: SET LOCAL app.tenant_id = '42'; at the start of each request's transaction
```
(b) Per-tenant rate and concurrency limits; per-tenant connection caps; quotas; fair queueing; routing the largest tenants to dedicated resources (hybrid pool plus silo). Heavy-tailed tenant sizes mean one shard will hold the whale.
(c) A tenant-isolation contract test: create data as tenant A, then call every read endpoint as tenant B and expect 404 or an empty result; run in CI.
</details>

## E. Redraw from memory

### Drill E1. Diagrams

Redraw: (1) the ERD of orders, order lines, billing invoices, with catalog and identity referenced by ID only; (2) the strangler migration sequence (stages 1-4). Compare with sections 4.3 and 10.

<details><summary>Answer</summary>

Checklist for (1): order line keyed by `(order_id, line_no)`; `unit_price_cents` stored as a **snapshot**; dotted, FK-less relationships to the other contexts; invoice references the order by ID only. Checklist for (2): facade in front; stage 1 100% old; stage 2 shadow (response discarded, diffed); stage 3 canary 1%, 10%, 100% with rollback; stage 4 old path removed.

```mermaid
erDiagram
  ORDERS_ORDER ||--|{ ORDERS_LINE : contains
  ORDERS_ORDER }o..|| IDENTITY_USER : "user_id (no FK)"
  ORDERS_LINE }o..|| CATALOG_PRODUCT : "product_id (no FK)"
  BILLING_PAYMENT }o..|| ORDERS_ORDER : "order_id (no FK)"
  ORDERS_ORDER { text id PK  text user_id  text status  bigint total_cents }
  ORDERS_LINE { text order_id PK  int line_no PK  text product_id  int quantity  bigint unit_price_cents }
  BILLING_PAYMENT { text id PK  text order_id  text idempotency_key  text status }
  CATALOG_PRODUCT { text id PK }
  IDENTITY_USER { text id PK }
```
</details>
