# Module 03 review: Data modeling and database design

Part 1 is twenty self-check questions. Answer each one aloud or in writing before opening the fold; if your answer lacks the numbers or the failure mode, you do not own the idea yet. Part 2 is four interview-style prompts with a scoring rubric (section 2.5). All SQL is PostgreSQL 16.

Pointers: `README.md` (lesson), `labs.md`, `drills.md` for arithmetic practice, and `project.md` for the end-to-end exercise.

---

## Part 1: Self-check questions

### Q1. Reading cardinality

In Mermaid, what do `USERS ||--o{ ORDERS`, `ROOMS |o--o{ TALKS` and `ORDERS ||--|{ ORDER_ITEMS` say in plain words? Which of the three can a plain relational constraint fully enforce?

<details><summary>Answer</summary>

* `USERS ||--o{ ORDERS`: each order belongs to exactly one user; a user has zero or more orders. Enforced by `orders.user_id NOT NULL REFERENCES users`.
* `ROOMS |o--o{ TALKS`: each talk has zero or one room; a room hosts zero or more talks. Enforced by a nullable FK `talks.room_id`.
* `ORDERS ||--|{ ORDER_ITEMS`: each line belongs to exactly one order; an order has **one or more** lines. The "one or more" half is not expressible with a plain constraint (the order row exists before its first line). It needs a deferred constraint trigger, or discipline in the transaction that creates orders plus a test that finds orders without lines.

The symbol next to an entity describes how many of that entity relate to one instance of the entity on the other side. Mixing up the direction is the most common ERD error.
</details>

### Q2. Three levels

What changes between a conceptual, a logical and a physical model? Name two decisions that belong only to the physical level.

<details><summary>Answer</summary>

Conceptual: entities and relationships in business language, no keys or types, for agreement with the domain owner. Logical: tables, attributes, keys, types, normalization, cardinality and optionality, independent of a specific engine's storage. Physical: how the engine stores and reaches the data: column order and alignment, index choice and type, partitioning, fill factor, tablespaces, table versus partitioned table, constraint implementation (partial unique index versus exclusion constraint), `UNLOGGED`. Two physical-only decisions: which indexes exist (and whether covering or partial), and partitioning (by what key, how many partitions). A logical ERD does not change when you add an index.
</details>

### Q3. Normal forms in one sentence each

State 1NF, 2NF, 3NF and BCNF precisely. Give the slogan and one table violating each.

<details><summary>Answer</summary>

* 1NF: every column holds a single atomic value of one type; no repeating groups (a `tags text` column holding `"a,b,c"` violates the spirit).
* 2NF: in 1NF, and no non-prime attribute depends on part of a candidate key. Violation: `order_lines(order_id, product_id, product_name, qty)` where `product_name` depends on `product_id` alone.
* 3NF: in 2NF, and for every non-trivial FD `X -> A`, either `X` is a superkey or `A` is prime. Violation: `employees(id, dept_id, dept_name)` with `dept_id -> dept_name`.
* BCNF: for every non-trivial FD `X -> Y`, `X` is a superkey (no prime-attribute escape clause). Violation: `Tutoring(student, subject, teacher)` with `teacher -> subject` (drill 3).

Slogan for 3NF: each non-key attribute depends on "the key, the whole key, and nothing but the key". BCNF removes the exception for prime attributes.
</details>

### Q4. Why not always BCNF?

Give the argument for stopping at 3NF in some designs and the argument for going further.

<details><summary>Answer</summary>

A lossless, dependency-preserving 3NF decomposition always exists; a BCNF one does not always (drill 3: `{student, subject} -> teacher` cannot be preserved when `teacher -> subject` is split out). If a dependency cannot be enforced by a single-table key, enforcement moves to triggers or application code, which fail silently. Stop at 3NF when BCNF would lose a dependency you need and you can bound the leftover redundancy (or enforce it with a composite foreign key, as in drill 3). Go to BCNF when the redundant dependency actually produces anomalies and the decomposition preserves everything. Beyond BCNF, 4NF matters when independent multivalued facts share a table (employee skills and languages in one table produce a cross product).
</details>

### Q5. Anomalies

Define update, insertion and deletion anomalies with one example each on `orders_wide(order_id, customer_id, customer_email, product_id, product_title, qty)`.

<details><summary>Answer</summary>

* Update anomaly: a customer changes e-mail; the value is repeated on every order row, and updating some but not all leaves two e-mails for one customer.
* Insertion anomaly: you cannot record a new product (title) until someone orders it (no order row to hold it), or a new customer until they order.
* Deletion anomaly: deleting the last order containing a product deletes the only copy of its title.

All three come from storing facts about different things (customers, products, orders) in one row. Normalization separates them so each fact is stored once.
</details>

### Q6. Snapshot versus reference

An order line stores `unit_price_cents`. A colleague says this violates 3NF because the price is "already in `products`". Respond.

<details><summary>Answer</summary>

The functional dependency `product_id -> price` holds for the **current catalog price**. The line records a different fact: the price **paid at the time of the order**, which depends on `{order_id, line_no}` (the whole key of the line), not on the product. They are different attributes with different dependencies, so storing the paid price on the line is correct 3NF. Normalizing it away makes history rewrite itself when the catalog changes (a BI report joined to the current price shows wrong revenue for old orders). The same reasoning applies to the shipping address on an order and the tax rate at purchase. The decision rule: is this a reference to current state, or a record of a past fact?
</details>

### Q7. When is denormalization justified?

Give the conditions under which you would denormalize, and the cost you must accept.

<details><summary>Answer</summary>

Justified when you can show all of: (1) a measured read-path problem (a join or aggregation that misses a latency budget, with the plan to prove it); (2) read:write ratio on the derived value is high (for example 100:1 or more); (3) staleness tolerance is defined; (4) you have a consistency mechanism and a reconciliation test. Mechanisms, in rising cost of ownership: stored in the same transaction by the application; trigger; materialized view with refresh; asynchronous projection from an event log. Costs: write amplification, drift risk (the derived value disagrees with its source), and hot rows when a counter aggregates many writers (drill 14). Without all four, keep the normalized form and add an index.
</details>

### Q8. Natural versus surrogate key

List the properties a primary key needs and give a case where a natural key is the right choice and one where it is not.

<details><summary>Answer</summary>

A key must be present (never null), unique, and stable (not changing in the lifetime of the row), and ideally small, because it is copied into every referencing row and index. Natural key good: ISO country code `char(2)`; the composite `(order_id, line_no)` of a line that nothing else references. Natural key bad: e-mail (changes, personal data), ISBN (missing for old books, reused, per-edition), SKU renamed by suppliers (drill 8). With a surrogate key, keep the natural identifier as a `UNIQUE` constraint: the business rule remains enforced, but the key stays stable and narrow.
</details>

### Q9. Key types at scale

Compare `bigint` identity, UUIDv4 and UUIDv7 as primary keys on a write-heavy table. What do you pay for each, with numbers?

<details><summary>Answer</summary>

* `bigint` identity: 8 bytes; inserts go to the right edge of the B-tree; index entry 20 bytes including the line pointer. Needs a central sequence (a coordination point and enumerable ids).
* UUIDv4: 16 bytes; random inserts touch every leaf page, so pages split everywhere (fill about 70 percent instead of 90), the working set of the index is the whole index, and each checkpoint produces many more full-page images in WAL. At 500,000,000 rows the PK index is about 20 GB versus 11 GB for `bigint`, plus 8 bytes per row in the heap and in every child FK column (drill 10).
* UUIDv7: 16 bytes; a time-ordered prefix keeps inserts near the right edge like a sequence, so it recovers most of the insert-rate and WAL behavior while allowing id generation without a central coordinator (offline clients, multiple services). Still 16 bytes everywhere, and it leaks creation time.

Choose `bigint` unless ids must be generated outside the database or must not be guessable; then UUIDv7 (and add a separate public token if enumeration is a security issue). Measure with Lab 3.
</details>

### Q10. Padding

Why does column order change table size? Give a rule and the size of the effect for a 100,000,000 row table.

<details><summary>Answer</summary>

Each column is aligned to its type's boundary (`bigint`, `timestamptz` 8; `int` 4; `smallint` 2; `boolean` 1; short `text` 1-byte header, no alignment), and the tuple length is rounded to a multiple of 8. A small column before a larger one wastes the gap. Rule: fixed-width 8-byte columns first, then 4, 2, 1, then variable-length columns, and put nullable ones last. For `boolean, bigint, boolean, bigint, int, boolean` the tuple is 68 bytes with its line pointer, reordered 52: 16 bytes per row, 1.6 GB on 100,000,000 rows (drill 11). The same applies to index keys: an `int` next to a `timestamptz` saves nothing (drill 9).
</details>

### Q11. Money

Why not `float` or the `money` type? What is the schema for a multi-currency order?

<details><summary>Answer</summary>

Binary floating point cannot represent most decimal fractions: in `double precision`, `0.1 + 0.2` is `0.30000000000000004`, and sums of many prices drift. The `money` type depends on the server's `lc_monetary` locale setting and has a fixed fractional precision, so restores and cross-locale queries can misread values. Use integer minor units (`bigint total_cents`) plus a `char(3)` currency code, because currencies have different exponents (JPY 0, USD 2, BHD 3): store the exponent in a `currencies` table or handle it in the application consistently. Or `numeric(p, s)` when you must carry fractional minor units (FX rates, per-unit prices at 4 or more decimals). Never sum across currencies without conversion; a `CHECK` or composite FK can enforce one currency per order.
</details>

### Q12. Time

When do you use `timestamptz`, when `timestamp`, and when do you store a time zone name?

<details><summary>Answer</summary>

`timestamptz` stores an absolute instant (internally UTC) and renders it in the session's `TimeZone`: use it for anything that happened or will happen at a point in the physical timeline (order created, token expires). `timestamp` (without time zone) stores a wall-clock reading with no instant meaning: use it for a civil time that is intentionally zone-less (a birthday, a store's opening hour as a time of day). A future local event ("every Monday at 09:00 in Berlin") must be stored as local time plus an IANA zone name (`Europe/Berlin`), because the UTC instant changes when the daylight-saving rules do. Never store local time without the zone. In reports, `date_trunc('day', created_at)` depends on the session zone: set it explicitly.
</details>

### Q13. Soft delete

What breaks with `deleted_at` columns and how do you mitigate it? When is archive or hard delete better?

<details><summary>Answer</summary>

Breaks: every query must filter `deleted_at IS NULL` (one missed filter leaks deleted rows); unique constraints now conflict with deleted rows (fix with a partial unique index `WHERE deleted_at IS NULL`); foreign keys still point at deleted rows; tables and indexes only grow; and it is not a privacy deletion. Mitigation: views or row-level security that hide deleted rows, partial indexes, a retention job. Prefer an archive table (move the row in one transaction; hot table stays small) when deleted data is rarely read, and a hard delete when the law requires erasure. Use a status column, not `deleted_at`, when "deleted" is one state among several in a state machine.
</details>

### Q14. State machines

How do you stop an order going from `delivered` back to `pending` in the database? Give two mechanisms and their limits.

<details><summary>Answer</summary>

(1) A transitions table or a `CHECK` on an events table that lists the legal `(from_status, to_status)` pairs (project.md section 6.2): each status change is inserted as an event, the constraint rejects illegal pairs, and the current status is derived or cached. Limit: it validates the event, not that `orders.status` equals the latest event; that needs a trigger or a composite FK that chains each event to the previous one. (2) A `BEFORE UPDATE` trigger on `orders` comparing `OLD.status` and `NEW.status` against the legal set. Limits: triggers are code outside the schema's declarative view, they can be disabled, and they are easy to bypass in bulk loads. A plain `CHECK (status IN (...))` only validates the value, not the move. Add a test for every illegal edge.
</details>

### Q15. Hierarchies

Compare adjacency list, closure table, materialized path (`ltree`) and nested sets on subtree reads, moves, storage and integrity.

<details><summary>Answer</summary>

| Model | Subtree read | Move a subtree | Storage | Integrity |
|---|---|---|---|---|
| Adjacency list (`parent_id`) | recursive CTE, cost proportional to subtree and depth | 1 row | smallest | FK to self; cycles need a check or trigger |
| Closure table | index range scan, no recursion | rewrites `S x (old + new ancestors)` rows | N x average depth rows | FKs on both columns; consistency by trigger or app |
| Materialized path / `ltree` | prefix or GiST query | rewrite path of every descendant | one column | path can disagree with parent unless generated |
| Nested sets | range query on `(lft, rgt)` | renumber about half the table | two integers | fragile; rarely worth it today |

Choose adjacency for small or move-heavy trees, closure or `ltree` for read-heavy and rarely changing trees (drill 15, Lab 4). Always measure the recursion depth you actually have.
</details>

### Q16. Polymorphic associations

A `comments` table has `target_type text` and `target_id bigint` pointing at posts, photos or videos. What is wrong and what are the alternatives?

<details><summary>Answer</summary>

A foreign key cannot reference "one of several tables", so the database cannot enforce that `target_id` exists, cannot cascade, and cannot prevent orphans. Alternatives: (1) one nullable FK column per target plus `CHECK (num_nonnulls(post_id, photo_id, video_id) = 1)` (real FKs, schema grows with each new type); (2) a supertype table `commentable(id, kind)` that posts, photos and videos reference with their own `id` as a PK+FK, and `comments` references `commentable` (one FK, extensible); (3) one comments table per target type (no polymorphism, duplicated code). Pick (2) for open-ended types, (1) for two or three stable types.
</details>

### Q17. EAV, JSONB, or columns

When is each right? What does the planner know in each case?

<details><summary>Answer</summary>

Columns: attributes known up front, queried and constrained (types, NOT NULL, CHECK, FKs, statistics per column). `jsonb`: sparse, tenant-defined or rapidly changing attributes that are mostly read whole; GIN index for containment (`@>`); the planner has little statistics on values inside the document (default selectivity guesses), you lose type and FK enforcement, and updating one key rewrites the whole document (TOAST for large ones). EAV (`entity, attribute, value`): almost never; it reimplements the catalog badly, needs a self-join per attribute, and turns a typed `WHERE` into string comparisons. A common pattern: columns for the 20 attributes you filter and join on, `jsonb` for the long tail, and promotion of a key to a column when it becomes a hot filter (Lab 5).
</details>

### Q18. Multi-tenancy

Compare shared tables with `tenant_id` (plus row-level security), schema per tenant and database per tenant. What makes cross-tenant references a schema-design problem?

<details><summary>Answer</summary>

Shared tables: cheapest to run and to migrate once; noisy neighbor and one bad query hits everyone; isolation relies on RLS policies and on every unique index including `tenant_id`. Schema per tenant: stronger isolation, per-tenant restore; catalog growth (thousands of schemas times tables) slows planning and `pg_dump`, and migrations run N times. Database per tenant: strongest isolation and per-tenant placement; highest connection and ops overhead. Cross-tenant references: a plain FK `order_items.product_id -> products(id)` happily links tenant A's line to tenant B's product. Fix: make the tenant part of the key: `UNIQUE (tenant_id, id)` on the parent and a composite FK `(tenant_id, product_id) REFERENCES products (tenant_id, id)` on the child, so the database rejects the crossing (Lab 8).
</details>

### Q19. Double-entry ledger invariants

List the invariants of a double-entry ledger and how each is enforced.

<details><summary>Answer</summary>

(1) Every transaction's entries sum to zero per currency: a deferred constraint trigger checked at commit (an immediate per-row check cannot work because the entries arrive one at a time). (2) Entries are immutable: no `UPDATE` or `DELETE` (revoke privileges, plus a trigger that raises); corrections are new reversing transactions. (3) Money is integer minor units with a currency; entries in different currencies in one transaction need explicit FX accounts. (4) Idempotency: a unique key per external operation so a retried request cannot post twice. (5) Balances are derived from entries (or a cached balance that is updated in the same transaction and reconciled), and overdraft rules need a lock on the account row or `SERIALIZABLE` to avoid two concurrent debits both passing the check. (6) Each entry belongs to exactly one account and one transaction (FKs, not null). See lesson section 10.1 and Lab 7 of `labs.md` (the ledger lab).
</details>

### Q20. Safe schema changes on Postgres 16

For each change say whether it takes a long lock or rewrites the table, and the safe form: add a column with a constant default; add a column with a volatile default; change `int` to `bigint`; add a foreign key; add a `NOT NULL`; create an index.

<details><summary>Answer</summary>

* `ADD COLUMN ... DEFAULT <constant>` (PostgreSQL 11 and later): metadata only, no rewrite; `now()` is stable and also evaluated once, so also no rewrite. A **volatile** default (`random()`, `clock_timestamp()`, `gen_random_uuid()`) rewrites the whole table under `ACCESS EXCLUSIVE`: add the column without a default, backfill in batches, then set the default.
* `ALTER COLUMN ... TYPE bigint` from `int`: full table rewrite under `ACCESS EXCLUSIVE`, and every index is rebuilt. Safe form: expand/contract with a new column, dual write, backfill, swap (project RC1 and Lab 9 pattern).
* `ADD FOREIGN KEY`: validating scans the child table while holding `SHARE ROW EXCLUSIVE` on both tables. Safe form: `ADD ... NOT VALID` (brief lock), then `VALIDATE CONSTRAINT` (only `SHARE UPDATE EXCLUSIVE`, writes continue). Index the child FK column or deletes on the parent will scan the child.
* `SET NOT NULL`: scans the table under `ACCESS EXCLUSIVE`. Safe form: add `CHECK (col IS NOT NULL) NOT VALID`, `VALIDATE`, then `SET NOT NULL` (PostgreSQL 12 and later skips the scan using the valid check), then drop the check.
* `CREATE INDEX`: blocks writes for its duration. Use `CREATE INDEX CONCURRENTLY` (two table scans, cannot run inside a transaction block; if it fails it leaves an `INVALID` index that you must drop and retry).
* Always set `lock_timeout` (for example 2 seconds) before DDL that needs `ACCESS EXCLUSIVE`, because the request queues behind long transactions and then blocks everything queued behind it.
</details>

---

## Part 2: Interview-style prompts

Each prompt is a 35 to 45 minute conversation. Practice with a timer and a whiteboard (or a Mermaid editor), out loud. Ask clarifying questions first; interviewers score that. Score yourself with the rubric in section 2.5 (or have a partner do it). A "strong answer" checklist is given for each prompt; it is a floor, not a script.

### 2.1 Prompt 1: Design a double-entry payments ledger

"We process payments for a marketplace. Buyers pay us, sellers are paid out, we take a fee, and refunds happen. Design the data model so finance can trust it."

Clarifying questions worth asking: currencies and FX; refund policy and partial refunds; scale (transactions per second, accounts); audit and retention; do we hold customer funds (liability accounts)?

<details><summary>Strong-answer checklist and common failures</summary>

Strong:
* Accounts (buyer funds, seller payable, fee revenue, bank/clearing), journal transactions, and entries with signed `amount_minor` (`bigint`) and `currency`; the entries of a transaction sum to zero per currency, enforced by a deferred constraint trigger.
* Immutable entries; corrections and refunds as new reversing transactions linked to the original; no `UPDATE`/`DELETE` rights.
* Idempotency key unique per external operation; payment attempts modeled separately from the ledger.
* Balances derived, with a cached or snapshot balance reconciled; overdraft check with row locking or `SERIALIZABLE`; hot account (the platform fee account) contention addressed (sharded or batched postings).
* Worked example with numbers: buyer pays 100.00, fee 10.00, seller payable 90.00; then a 30.00 partial refund and the entries it creates.
* Reconciliation: daily comparison against the bank/PSP report; the ledger sums to zero as a global invariant to test.
* A schema diagram and the access patterns: balance of an account, statement for a period, per-transaction audit.

Common failures: a `balance` column updated in place with no entries; floats; allowing updates; no idempotency; ignoring concurrency; one-sided entries; mixing currencies in a transaction without FX accounts.
</details>

### 2.2 Prompt 2: Design a booking system that never double-books

"We rent meeting rooms (and later, tables and equipment). Two people must never hold the same room for overlapping times. Design the schema, and tell me how it behaves when 50 people click 'book' for the same slot at once."

Clarifying questions: fixed-length slots or arbitrary ranges; holds before payment and how long they last; cancellations; capacity resources (30 seats) versus exclusive resources; time zones; recurring bookings.

<details><summary>Strong-answer checklist and common failures</summary>

Strong:
* Exclusive resources: `bookings(resource_id, during tstzrange, status)` with `EXCLUDE USING gist (resource_id WITH =, during WITH &&) WHERE (status <> 'cancelled')` (needs `btree_gist`); the constraint, not application code, guarantees the invariant. Explain the race of "SELECT then INSERT" under read committed and why the check-then-insert pattern loses.
* Behavior under 50 concurrent requests: one insert succeeds, 49 fail with the exclusion violation (SQLSTATE `23P01`); the application maps it to "slot taken"; no retry loop is needed; compare with `SELECT ... FOR UPDATE` on a resource row and with `SERIALIZABLE` (retries on `40001`).
* Holds: a `held` status with `expires_at`, an expiry job (or the constraint's predicate includes only unexpired holds); payment confirms the hold by status change; idempotency key on the request.
* Capacity resources: a counter `reserved <= capacity` checked by an atomic `UPDATE ... WHERE reserved + n <= capacity` (affected-rows check), or one row per seat with a unique constraint.
* Time zones: store instants in `timestamptz` and the resource's zone name; range bounds `[)` convention; adjacent bookings allowed.
* Access patterns and indexes: availability search for a resource and a day (GiST on `(resource_id, during)` serves it), a user's bookings; mention the cost of the GiST index on writes.
* Test plan: two concurrent sessions as in Lab 6.

Common failures: application-level check only; no mention of isolation levels; closed-interval bounds that forbid back-to-back bookings; no way to expire holds; storing slots as an enumerated table without saying why.
</details>

### 2.3 Prompt 3: Justify (or reject) a denormalization

"Our social app shows a like count on every post. The team wants a `like_count` column on `posts`. A celebrity post gets 5,000 likes per second. What do you do?"

Clarifying questions: read and write rates in general and for the tail; staleness tolerance (is a few seconds old fine?); must unlike work; do we need exact counts or "12.3k"?

<details><summary>Strong-answer checklist and common failures</summary>

Strong:
* Baseline: normalized `likes(post_id, user_id)` with a unique key; count on read is fine for small posts and impossible for the tail (400,000 rows per view; compute the multiplication).
* A counter column on `posts` works in the typical case; show why it fails for the celebrity post: updates serialize on the row lock, ceiling about `1 / lock-hold-time` (for example 1 ms gives 1,000 per second, so 5,000 per second is not feasible; drill 14), the wide `posts` row is rewritten on each like (bloat, HOT constraints), and a rollback of the like transaction must roll back the count.
* Better designs with their costs: counters in a separate narrow table (`post_counters`) so `posts` stays cold; sharded counter rows (needs at least 5 shards at 1 ms hold with zero headroom, so 8 to 16) summed on read; an append-only log of likes with asynchronous aggregation into a cached count (seconds of staleness, exactness restored by reconciliation); or an in-memory counter flushed periodically (loses counts on crash unless the log is the source of truth).
* Consistency story: how the count is reconciled with `count(*)` from the likes table, the drift alert, and the repair.
* Decision: hybrid, for example exact `count(*)` for small posts, sharded or async counters above a threshold; state the threshold and how it is chosen from measurements.
* Mentions that the unique `(post_id, user_id)` constraint must remain the source of truth for "has this user liked this" regardless of the counter.

Common failures: "just add the column" without discussing the hot row; "use a cache" with no source of truth; ignoring unlike and deletion; no reconciliation.
</details>

### 2.4 Prompt 4: Marketplace schema, then evolve it

"Design the schema for a marketplace where buyers order products from sellers. In 20 minutes we will change a requirement." Then, after your design: "Orders can now contain items from several sellers, each shipped and settled separately. Show the change and how you would migrate 500 million existing order lines without downtime."

Clarifying questions: scale, who owns catalog data, returns, payments, whether a seller has multiple warehouses, reporting needs.

<details><summary>Strong-answer checklist and common failures</summary>

Strong:
* Initial model: users, products, orders, order lines (composite key), payments, status history; price and address snapshots; money in minor units; constraints for state transitions; keys with justification (identity versus UUID).
* Access patterns stated first, with indexes mapped to them (customer order list with keyset pagination, order detail, seller dashboard).
* Evolution: introduce a `seller_orders` entity (one per seller per order), move status to it, keep a derived order status; lines reference `seller_order_id`.
* Migration as expand, backfill, contract: add nullable `seller_id` and `seller_order_id` to lines; create one `seller_orders` row per existing order (all existing orders have one seller or a default seller); dual write; batched backfill by key range with pauses (compute duration: 500,000,000 rows in batches of 10,000 is 50,000 batches; at 0.15 s each about 2.1 hours); `NOT VALID` FKs then validate; `CREATE INDEX CONCURRENTLY`; switch reads; contract. Lock levels named, `lock_timeout` used, rollback plan stated.
* Watches the consequences: the primary key of lines changes or a new FK appears; reports that grouped by order status; settlement now per seller; WAL and replica lag during the backfill.
* Verification: row counts, checksum or totals reconciliation (sum of line amounts per order before and after), orphan checks.

Common failures: renaming columns in place; a single `UPDATE` of 500 million rows; adding `NOT NULL` first; forgetting the old code during the rolling deploy; no verification.
</details>

### 2.5 Scoring rubric (all four prompts)

Score each criterion 0 to 4 (0 absent, 1 weak, 2 adequate, 3 strong, 4 excellent). Weighted total out of 100.

| Criterion | Weight | 1 (weak) | 2 (adequate) | 3 (strong) | 4 (excellent) |
|---|---|---|---|---|---|
| Requirements and clarification | 10 | Starts drawing immediately | Asks about features | Asks about scale, consistency and failure; states assumptions | Quantifies load and tail (skew, hot keys), confirms non-goals, sets success criteria |
| Model correctness | 25 | Missing entities or wrong cardinality | Correct entities, some keys or optionality wrong | Correct ERD with keys and cardinality; normalization justified | Also covers snapshots versus references, state machine, history, and which rules are not enforceable |
| Invariants in the database | 20 | Relies on the application | Some constraints (NOT NULL, FK) | Unique, CHECK, exclusion or deferred constraints chosen for each rule | Each invariant mapped to a mechanism and a test; limits of each mechanism named |
| Access patterns and indexes | 15 | Indexes "on everything" or none | Indexes for the main query | Indexes derived from queries, with composite order and partial or covering where useful | Sizes and write cost estimated with arithmetic; says which index not to build |
| Trade-offs and numbers | 15 | Assertions ("it scales") | One alternative named | Several options with costs; at least one calculation | Calculations drive the decision; names the revisit trigger |
| Concurrency and failure | 10 | Not discussed | Mentions transactions | Names isolation, lock or constraint behavior under contention, and retries | Predicts the exact failure under a concurrent scenario and the SQLSTATE the application sees |
| Evolution and operations | 5 | "Just alter the table" | Mentions migration | Expand/contract with lock awareness | Durations estimated, verification and rollback described |

Weighted score = sum of (score / 4 x weight). Interpretation: 85 to 100: hire-level answer for a senior role; 70 to 84: solid, rehearse the weakest criterion; 50 to 69: you know the vocabulary, not yet the mechanisms: redo the matching lab and drill; below 50: reread the lesson sections named in the prompt and retry in a week. Record your scores per criterion; the pattern across prompts (always weak on concurrency, for example) tells you what to study.
