# Module 15b: Case studies II, advanced and infrastructure designs

Ten designs worked end to end: payments with a double-entry ledger, ride hailing, video upload and streaming, a distributed job scheduler and workflow engine, search autocomplete plus a web crawler, collaborative document editing, a metrics system ingesting 10M points/s, a distributed cache and CDN, flash-sale ticket booking, and a multi-region active-active design exercise. These are harder than the designs in module 15a because each has a *correctness* core (money, inventory, convergence, exactly-one-owner) or an *infrastructure* core (ingest rate, fan-out, hot keys) that a box-and-arrow diagram does not touch.

Prerequisites: module 15a (the template and rubric are reused unchanged), and modules 05 (consistency), 06 (caching), 08 (messaging), 09 (distributed systems theory), 10 (reliability), 12 (observability), 14 (storage and search). Mechanisms from those modules are named and used, not re-derived.

Conventions: every number marked `~` is approximate or hardware-dependent; measure it on your machine with the lab. Peak traffic is 3x the daily average unless stated. A day is 86,400 s, so 1M events/day is 11.6/s. Exercises (labs, build specs) are language-agnostic: HTTP, SQL, files, metrics. Shell snippets use `seq`, `awk`, `sort` and `shuf`; on macOS install GNU coreutils (`gshuf`) or substitute `awk`. Rust appears only in the examples in section 12 and every snippet there was compiled with `rustc --edition 2024` and run with its assertions.

---

## 1. How to read this module

The 15a template has ten parts. Ten designs at full length would be a book, so this module condenses the parts without dropping any:

| 15a part | Where it lives here |
|---|---|
| Requirements, Estimation, API | X.1 |
| Data model (ERD) | X.2 (omitted only where the data is not the point: cache, autocomplete) |
| Architecture | X.3 |
| Deep dives | X.4 (the mechanism, formulas, a counter-example) |
| Failure analysis | X.5 (symptom, detection, mitigation) |
| Capacity plan, Trade-offs, Evolution | X.6 |
| Variations | X.7 (three "what if requirements change" cases) |
| Lab and Build spec | X.8 and X.9, with the rubric focus |

Scoring uses the 15a weights (requirements 10, estimation 15, API and data model 15, architecture 15, deep dives 20, failure analysis 15, trade-offs and evolution 10; 70 is competent, 85 is staff-level). Each design adds a "Rubric focus" line: the specific things full marks require. Any unquantified claim ("scales well") loses points automatically.

Three recurring shapes explain most of the advanced designs. Learn to spot which one you are in.

1. **Single-owner correctness.** Something must be decided exactly once (a charge, a seat, a driver assignment, a job run, a document revision). The mechanism is always: a unique key or conditional write as the arbiter, an idempotency key so retries are safe, and a lease with a fencing token when a process holds ownership over time.
2. **Hot spot under skew.** One row, key, cell or document receives a large fraction of traffic (fee-revenue account, the flash-sale counter, a viral video segment, downtown at 6 pm, a CEO's all-hands doc). The mechanism is: split the hot thing (buckets, sub-accounts, replicas), absorb in front (cache, waiting room, single-flight), or serialize deliberately and cheaply (one sequencer per document).
3. **Eventual convergence.** Replicas that never talk synchronously must agree later (OT/CRDT, multi-region, ledger vs PSP report). The mechanism is a merge function with proven properties (commutative, associative, idempotent, or a total order), plus a reconciliation process that measures divergence instead of assuming zero.

---

## 2. Design 1: Payments system (idempotency, double-entry ledger, reconciliation, PSP failures)

### 2.1 Requirements, estimation, API

Functional: a merchant creates a payment (authorize, capture, or both), refunds it (full or partial), and receives payouts; the platform keeps a balance per merchant; webhooks notify merchants. A PSP (payment service provider or acquirer) does the card network work; we integrate with one or more PSPs. Card data never touches us (tokenized by the PSP; PCI scope out of this design).

Non-functional: 1.7k payments/s peak (50M/day = 579/s avg); API p99 under 300 ms *excluding* PSP time (PSP p99 is typically 1-3 s, approximate); create availability 99.99%; **durability: an acknowledged payment is never lost; correctness over availability under partition (CP for money movement)**; ledger invariants hold at all times (section 2.4); reconciliation exceptions under 0.01% of payments after T+3.
Non-goals: fraud scoring (a hook, not a design), tax, card vaulting.

Estimation. A captured payment posts one ledger transaction of ~4 lines (customer funds, merchant payable, platform fee revenue, PSP fee expense). 50M x 4 = 200M lines/day, ~100 B each, x2 for indexes = ~40 GB/day, ~14.6 TB/year; peak 6.8k line inserts/s, which one Postgres primary can absorb (~10-30k simple inserts/s, approximate) but *not* if every transaction also updates a balance row on a hot account (section 2.4). Payment, attempt and event rows add ~3 state transitions per payment, ~150M rows/day.

```
POST /v1/payments        Idempotency-Key: <uuid>   {amount_minor, currency, source_token, capture:true}
                         -> 201 {id, status} | 200 replay of a stored response | 409 key in progress
                            422 same key, different body | 402 declined | 202 {status:"unknown"}  (PSP outcome pending)
POST /v1/payments/{id}/refunds   Idempotency-Key  {amount_minor}   -> 201 | 422 exceeds captured-minus-refunded
POST /v1/webhooks/psp    (PSP -> us; HMAC-signed; at-least-once, unordered)
GET  /v1/ledger/accounts/{id}/balance?as_of=
```

Money is `i64` minor units plus an ISO 4217 currency code. Currency exponents differ (JPY 0, USD 2, KWD 3), so the exponent is looked up, never assumed. Never floats.

### 2.2 Data model

```mermaid
erDiagram
    MERCHANT ||--o{ PAYMENT : owns
    PAYMENT ||--o{ PAYMENT_ATTEMPT : tried_as
    PAYMENT_ATTEMPT ||--o{ PSP_EVENT : reported_by
    MERCHANT ||--o{ IDEMPOTENCY_KEY : scopes
    PAYMENT ||--o{ LEDGER_TXN : posts
    LEDGER_TXN ||--|{ LEDGER_LINE : has
    ACCOUNT ||--o{ LEDGER_LINE : debited_credited
    SETTLEMENT_ITEM }o--o| PAYMENT : matches
    PAYMENT {
        uuid payment_id PK
        bigint merchant_id FK
        bigint amount_minor
        char3 currency
        text status
        bigint captured_minor
        bigint refunded_minor
        timestamptz created_at
    }
    PAYMENT_ATTEMPT {
        uuid payment_id PK
        int attempt_no PK
        text psp
        text psp_idem_key "deterministic: payment_id plus attempt_no"
        text state
        text psp_reference
    }
    IDEMPOTENCY_KEY {
        bigint merchant_id PK
        text key PK
        bytea request_hash
        text state "in_progress or done"
        int response_code
        jsonb response_body
        timestamptz expires_at
    }
    PSP_EVENT {
        text psp_event_id PK
        uuid payment_id FK
        text type
        jsonb body
        timestamptz received_at
    }
    LEDGER_TXN {
        uuid txn_id PK
        uuid payment_id FK
        text kind "capture refund settlement payout adjustment"
        timestamptz posted_at
    }
    LEDGER_LINE {
        uuid txn_id PK
        int line_no PK
        bigint account_id FK
        bigint amount_minor "signed: debit positive, credit negative"
        char3 currency
    }
    ACCOUNT {
        bigint account_id PK
        text kind "asset liability revenue expense"
        text owner
        char3 currency
    }
    SETTLEMENT_ITEM {
        text psp_reference PK
        date settlement_date
        bigint gross_minor
        bigint fee_minor
    }
```

Ledger rules, enforced in the database and in a continuous checker (section 12.1):

* **I1 balanced:** for every `txn_id` and currency, `sum(amount_minor) = 0`.
* **I2 immutable:** lines are append-only; corrections are new reversing transactions, never UPDATE or DELETE (revoke those privileges from the app role).
* **I3 at least two lines**, and the global sum over all accounts per currency is 0.
* **I4 no double application:** `(txn_id, line_no)` is a primary key; the transaction id is derived from the business event (`capture:{payment_id}:{attempt_no}`), so replays collide instead of double-posting.
* **I5 non-negative where promised:** customer wallet and merchant payable accounts must not cross zero in the wrong direction; enforced by a conditional insert or a deferred constraint trigger, not by a read-then-write.

### 2.3 Architecture

```mermaid
flowchart LR
    M[Merchant] --> GW[API gateway]
    GW --> PS[Payment service]
    PS -->|1 insert idem key + payment + attempt, one txn| DB[(Postgres: payments + ledger)]
    PS -->|2 call with deterministic PSP idem key| PSP[PSP]
    PS -->|3 CAS state + post ledger txn, one txn| DB
    PSP -->|webhooks| WH[Webhook ingester]
    WH --> DB
    DB --> OB[Outbox relay]
    OB --> K[[Kafka]]
    K --> N[Merchant webhook sender]
    R[Reconciler, daily] --> DB
    R --> SF[(PSP settlement files)]
    R --> BANK[(Bank statements)]
    R --> EX[(Exceptions queue)]
    CHK[Invariant checker, continuous] --> DB
```

The three-step shape matters: *record intent, call out, record outcome*, with no database transaction held open across the PSP call (a held transaction during a 3 s PSP call at 1.7k/s means ~5k open transactions and pool exhaustion).

### 2.4 Deep dives

**Idempotency, precisely.** Table `idempotency_key(merchant_id, key)` with a unique constraint. Step 1 runs `INSERT ... ON CONFLICT DO NOTHING` in the same transaction that creates the payment and attempt rows. Outcomes: inserted (we own the request); conflict with `state=done` and equal `request_hash` (replay the stored response byte for byte, status code included, *including stored failures*); conflict with a different hash (422: the client reused a key for a different request, which is a client bug worth surfacing); conflict with `in_progress` (409, or wait briefly). Retention must exceed the longest client retry horizon: Stripe's documented behaviour is that keys may be pruned after at least 24 hours; choose at least 7 days if mobile clients retry from queues. After expiry a replay is a *new* payment, so the horizon is a correctness parameter, not a storage knob.

**The unknown outcome.** The PSP call times out at 2 s. Did the charge happen? Unknown. Rules: (1) never mark FAILED on a timeout; mark the attempt `UNKNOWN`; (2) retry only with the *same* PSP idempotency key (derived from `payment_id` and `attempt_no`, stored before the call), so the PSP deduplicates; (3) a resolver polls the PSP by our reference with backoff (1 s, 5 s, 30 s, 5 min, then hourly for 24 h), and webhooks race it; whichever arrives first transitions the state machine, the other is a no-op; (4) UNKNOWN payments older than the SLO page a human. Counter-example that bites real systems: on timeout, "retry on a second PSP". If the first charge actually succeeded, the customer is charged twice and no idempotency key spans two PSPs. Cross-PSP failover is only safe from a *definitive* decline or after a confirmed void.

```mermaid
stateDiagram-v2
    [*] --> CREATED
    CREATED --> AUTH_PENDING : attempt recorded
    AUTH_PENDING --> AUTHORIZED : psp ok
    AUTH_PENDING --> FAILED : definitive decline
    AUTH_PENDING --> UNKNOWN : timeout or 5xx
    UNKNOWN --> AUTHORIZED : resolver or webhook
    UNKNOWN --> FAILED : resolver or webhook
    AUTHORIZED --> CAPTURED : capture ok, ledger posted
    AUTHORIZED --> VOIDED : void or auth expiry
    CAPTURED --> PARTIALLY_REFUNDED
    CAPTURED --> REFUNDED
    PARTIALLY_REFUNDED --> REFUNDED
```

Transitions are conditional updates (`UPDATE payment SET status='CAPTURED' WHERE id=$1 AND status='AUTHORIZED'`, zero rows means someone else got there first). Webhooks are at-least-once and can arrive out of order (a `captured` event before the `authorized` event), so apply an event only if it names a legal transition from the current state, dedupe on `psp_event_id`, and for ambiguous cases fetch authoritative state from the PSP rather than trusting the payload. Authorization holds expire (typically about 7 days for card payments, varying by network and card type; approximate), so an AUTHORIZED payment needs a void-or-capture timer.

**Hot accounts.** Every captured payment credits `platform_fee_revenue`. If posting does `UPDATE account SET balance = balance + x`, that row serializes at roughly 1/lock-hold-time: with ~1 ms hold, ~1k updates/s ceiling, below our 1.7k/s peak. Options: (a) no stored balance; balance = latest snapshot plus `sum(lines)` since, snapshots written by a background job (reads cost a bounded scan; writes never contend); (b) split the account into K=64 sub-accounts, pick `hash(txn_id) mod K`, sum on read; (c) a balance cache updated asynchronously for display only. Accounts with a no-overdraft rule (I5) cannot use (a) naively: enforce with a per-account bounded counter or conditional insert on the (low-traffic) merchant payable account, and keep hot *revenue* accounts unconstrained.

**Splitting fees without losing a cent.** 2.9% + 30 on 1,999 minor units is 87.971; round to 88, and when one amount is split across three parties use the largest-remainder method so the pieces sum exactly to the whole. Any residual goes to an explicit `rounding` account. Floats or per-party independent rounding create lines that do not sum to zero (I1 fails by 1 minor unit, silently, at 1.7k/s).

**Sharding.** Shard by `merchant_id`: a payment, its attempts and its ledger transaction live on one shard, so postings stay single-shard ACID. Platform-wide accounts (fee revenue, PSP receivable) exist *per shard* and are summed for reporting. A cross-shard transfer (merchant A to merchant B) is the one case needing a saga or two-phase approach: post to a per-shard `transit` account on each side and reconcile the transit accounts to zero.

**Reconciliation.** Three-way: internal ledger vs PSP settlement report (daily file keyed by `psp_reference`, T+1 to T+2) vs bank statement (settlement deposit total). Join on `psp_reference`; classify each row: matched; in ledger but not at PSP (we think captured, they say no: the dangerous one); at PSP but not in ledger (we lost an event: post a repair transaction); amount mismatch; fee mismatch; timing (appears next day). Exceptions go to a work queue with an age; the exit criterion is *zero unexplained difference* between sum of PSP settlement lines and bank deposit. Reconciliation is detective control: it finds what idempotency and state machines failed to prevent.

### 2.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Client retries after timeout | Duplicate charges if naive | Count of `(merchant, key)` conflicts; PSP served count > distinct payments | Idempotency table; deterministic PSP key |
| PSP timeout/5xx | Payments in UNKNOWN, merchant sees 202 | UNKNOWN age histogram | Resolver by reference; never fail-open to another PSP; circuit breaker on PSP success rate |
| App crashes after PSP success, before commit | Charged but ledger empty | Reconciliation "at PSP, not in ledger"; attempts stuck in AUTH_PENDING over 60 s | Attempt row is already durable; resolver finishes it |
| Webhook duplicate / out of order | State regress, double ledger post | `psp_event_id` conflicts; illegal-transition counter | Dedupe plus legal-transition check; posting keyed by business event |
| Ledger imbalance (code bug) | I1 violation | Continuous checker (sum per txn), alert at 1 | Block deploy; post reversal; checker runs on the replica every minute over the newest 10 minutes and nightly over everything |
| Hot account contention | p99 spikes, lock waits | `pg_stat_activity` wait_event Lock | Sub-accounts or snapshot-plus-lines |
| PSP outage | Declines, UNKNOWN pile-up | PSP success rate under 95% | Route to second PSP for *new* payments; hold, do not retry, UNKNOWN ones |
| Reconciliation mismatch grows | Exceptions queue age | Unmatched count over 0.01% | Per-class runbooks; freeze payouts for affected merchants |

### 2.6 Decisions, capacity, rejected alternatives

Postgres (ACID, constraints, `ON CONFLICT`) beats a NoSQL store here: the invariants (I1, I4, I5) are constraints and conditional writes, and 6.8k line inserts/s is modest. Start with 1 primary + 2 synchronous-or-quorum replicas for RPO 0 (accept +1-2 ms commit latency in-region); shard by merchant when the primary passes ~50% CPU or 2 TB; partition ledger lines monthly and detach old partitions to cold storage after the audit window. Rejected: event sourcing *as the only store* (excellent audit, but the invariants need constraints on current state; use the ledger itself as the append-only history); Kafka as the system of record (no conditional writes, no uniqueness); 2PC between app DB and PSP (the PSP cannot participate; idempotent retries plus reconciliation replace it). At 10x: shard by merchant, move reconciliation to a batch engine, add a PSP router with per-route success-rate scoring.

### 2.7 Variations

1. **Multi-currency and FX.** I1 holds *per currency*; a conversion posts two balanced transactions touching an FX position account in each currency, with the rate stored on the transaction. Unrealized FX gain or loss is a reporting query over position accounts, not a ledger edit. Rounding policy must be written down.
2. **Marketplace splits, reserves, delayed payouts and chargebacks.** More accounts (seller payable, reserve, dispute holds). Chargebacks arrive weeks to months after capture (card network dispute windows are on the order of 120 days; approximate), so merchant payable can go negative and a reserve policy is a risk decision, not a bug. Payouts become a state machine of their own with bank-file idempotency.
3. **Two or more PSPs with routing.** Cost and success-rate routing, but UNKNOWN handling now spans PSPs: you may not route a retry elsewhere until the first PSP confirms or voids. Per-PSP circuit breakers; per-route idempotency namespaces; reconciliation runs per PSP.

### 2.8 Lab spec (lab 15b.1: ledger invariants and idempotency under failure)

Seeds: 1501 (trace), 1502 (duplicate selection). Build the three-step payment service with any language and Postgres (`infra/compose/postgres.yml`). Use `sdm backend` as a toy PSP (`latency_ms` lognormal mean 80, `error_rate` 0.05) and put `sdm proxy` between service and PSP. Generate a realistic mix with `sdm gen trace --kind payments --rate-per-sec 1000 --duration 120s --seed 1501 --out pay.trace`. For duplicate testing, build a path file: `seq 1 200000 | sed 's#^#/v1/pay?ref=#' > paths.txt`, then append a random 20% of its lines again (`awk 'BEGIN{srand(1502)} rand()<0.2' paths.txt >> paths.txt`) and let your service use `ref` as the idempotency key. Drive with `sdm load http --url http://localhost:8080 --method POST --path-file paths.txt --rps 1000 --duration 3m --warmup 10s --report json`.

Measure: payments created, duplicates replayed, PSP `served` from `GET /__admin/stats` vs distinct refs (the naive-retry baseline shows served above distinct; the keyed run shows equality if your toy PSP dedupes, or at most +retries if it does not), p50/p99, rows in `ledger_line`. Invariant queries must return zero rows: `SELECT txn_id, currency FROM ledger_line GROUP BY 1,2 HAVING sum(amount_minor) <> 0;` and `SELECT txn_id FROM ledger_line GROUP BY 1 HAVING count(*) < 2;`. Export lines (`COPY ... TO`) and run `sdm util checksum ledger.csv` before and after each failure so a restore or replica promotion is provably lossless.
Expected: unbalanced txn count 0, duplicate charges 0, p99 (excluding PSP) under 100 ms at 1k/s on a laptop (approximate).
Break it: (1) `kill -9` the service between PSP response and the outcome commit, 3 times under load; (2) `POST /faults` on the proxy with `drop_rate` 0.2 and then `blackhole: true` for 30 s; (3) insert a deliberately unbalanced transaction and confirm the checker, not a human, finds it within its interval. Falsifiable expectation: after recovery no attempt stays in AUTH_PENDING over 60 s and the checksum of the ledger equals the checksum recomputed from the payment states.

### 2.9 Build spec (scaled down) and rubric

Implement `POST /v1/payments` and `POST /v1/payments/{id}/refunds` with idempotency and a ledger, an invariant checker, and a reconciler that diffs a PSP settlement CSV against the ledger. Acceptance: (a) 1,000 payments/s for 5 min, p99 under 250 ms with a 50 ms PSP stub; (b) 20% duplicate keys produce exactly one charge each (PSP stub counts distinct references); (c) three `kill -9` rounds under load leave 0 unbalanced transactions and 0 payments stuck over 60 s; (d) the reconciler, given a settlement file with 0.1% injected defects (missing, extra, wrong amount), reports exactly the injected set; (e) 200 concurrent refunds of 1 on a payment captured for 100 yield at most 100 successes and `refunded_minor <= captured_minor`.

**Rubric focus:** deterministic PSP idempotency key persisted before the call; the UNKNOWN state and why timeout is not failure; invariants as constraints with the hot-account solution; reconciliation as a classified three-way join; the cross-PSP double-charge counter-example.

---

## 3. Design 2: Ride hailing (geospatial matching and surge pricing)

### 3.1 Requirements, estimation, API

Functional: riders request a trip with pickup and destination and see a price quote; the system offers the trip to nearby available drivers; a driver accepts; both see live position; fare is computed from distance, time and a surge multiplier; trip history and receipts.

Non-functional: 10M trips/day (116/s avg, ~350/s peak); 1M drivers online at peak; match (request to driver assigned) p95 under 5 s; location staleness under 5 s; nearby-driver query p99 under 15 ms; availability 99.95% for request and dispatch; a driver must never receive two simultaneous offers or two assigned trips. Non-goals: routing engine internals (treated as an ETA service), driver onboarding, payments (module design 1).

Estimation. Locations: 1M drivers x one update per 4 s = 250k updates/s, ~60 B each = 15 MB/s. **The geo index is tiny**: 1M x ~100 B = ~100 MB. So the problem is *update rate and availability*, not capacity; shard by city or region for blast radius, locality and CPU, not memory. Trips: 10M x (row ~1 KB + breadcrumbs 20 min / 4 s = 300 points x ~24 B = 7 KB) = ~80 GB/day, mostly breadcrumbs, which go to cheap append-only storage. Matching queries: ~350 requests/s x ~3 candidate searches x top-10 = ~1k kNN/s, negligible next to the update stream.

```
PUT  /v1/drivers/{id}/location   {lat, lon, heading, speed, ts}      -> 204   (UDP-like: fire and forget semantics)
POST /v1/trips                   Idempotency-Key {pickup, dest}      -> 201 {trip_id, quote_id, price}
POST /v1/offers/{offer_id}/accept                                    -> 200 | 409 expired or taken
GET  /v1/nearby?lat=&lon=&k=5                                        -> [{driver_id, dist_m}]   (internal)
```

### 3.2 Data model

```mermaid
erDiagram
    RIDER ||--o{ TRIP : requests
    DRIVER ||--o{ TRIP : serves
    DRIVER ||--|| VEHICLE : drives
    TRIP ||--o{ TRIP_EVENT : logs
    TRIP ||--o{ OFFER : generates
    TRIP }o--|| FARE_QUOTE : priced_by
    SURGE_SNAPSHOT ||--o{ FARE_QUOTE : sourced_from
    TRIP {
        uuid trip_id PK
        bigint rider_id FK
        bigint driver_id FK
        text state
        int pickup_cell
        timestamptz requested_at
        bigint fare_minor
    }
    OFFER {
        uuid offer_id PK
        uuid trip_id FK
        bigint driver_id FK
        text state "pending accepted declined expired"
        timestamptz expires_at
    }
    FARE_QUOTE {
        uuid quote_id PK
        bigint base_minor
        numeric surge_multiplier
        timestamptz valid_until
    }
    SURGE_SNAPSHOT {
        bigint h3_cell PK
        timestamptz window_start PK
        int open_requests
        int available_drivers
        numeric multiplier
    }
    TRIP_EVENT {
        uuid trip_id PK
        int seq PK
        text kind
        timestamptz ts
    }
```

Driver *locations are not in this model*: they live in an in-memory index keyed by cell, last-write-wins, never persisted per update (a crashed index rebuilds itself within two update intervals, ~8 s, because drivers keep sending). Breadcrumbs are sampled to the trip log.

### 3.3 Architecture

```mermaid
flowchart LR
    D[Driver app] -->|location 250k/s| LG[Location gateway]
    LG --> LI[Geo index shards by city, in memory]
    R[Rider app] --> TS[Trip service]
    TS --> MS[Matching service]
    MS -->|candidates within radius| LI
    MS -->|ETA for top 10| ETA[Routing / ETA service]
    MS -->|CAS driver AVAILABLE to OFFERED| DS[(Driver state store)]
    MS --> OF[Offer push via websocket]
    OF --> D
    TS --> DB[(Trip DB)]
    LI -->|counts per cell| SG[Surge calculator, 60 s tick]
    TS -->|open requests per cell| SG
    SG --> PQ[Pricing service]
    PQ --> TS
```

### 3.4 Deep dives

**Choosing a spatial index.**

| Index | Mechanism | Strengths | Weaknesses | Choose when |
|---|---|---|---|---|
| Geohash | Interleave lat/lon bits (Z-order), base32 string; prefix = cell. Precision 5 is ~4.9 km x 4.9 km, 6 is ~1.2 km x 0.6 km, 7 is ~150 m x 150 m | Trivial; works as a sorted-key prefix scan in any KV store | Cells distort with latitude; Z-curve jumps mean adjacent points can have unrelated prefixes, so queries must also check the 8 neighbors | Simple, KV-backed |
| H3 (Uber) | Hexagonal hierarchical grid; resolution 8 hex is ~0.74 km2 (edge ~460 m), resolution 9 ~0.1 km2 | Every neighbor equidistant (6 neighbors, no corner case), good for aggregation like surge | Library dependency; 12 pentagon cells; hexagons do not nest exactly | Aggregation and neighbor logic dominate |
| S2 (Google) | Sphere mapped to a cube, Hilbert curve cell ids, region covering | Hilbert preserves locality better than Z; covers arbitrary regions | Square cells, 4 or 8 neighbors | Geofencing and complex regions |
| Quadtree | Recursive split when a cell exceeds capacity (e.g. 100 drivers) | Adapts to density: downtown deep, suburbs shallow | Rebalancing under moving points; pointer-chasing | Highly skewed density |
| k-d tree / R-tree | Space partition trees | Exact kNN, fewer cells scanned | Poor for 250k updates/s (rebuild or lock) | Static data (points of interest) |

For a high-update moving-point workload, a flat grid (geohash or H3) in a hash map wins: an update is O(1) (remove from old cell, add to new, usually the same cell). Choose the cell size so that the average cell holds ~5-30 drivers in dense areas; if cells are too small a kNN query visits many empty cells, too large and you scan many points. A geohash is a quadtree flattened to a string, and the Rust sketch in section 12.2 uses the same Morton interleaving.

**Nearest-neighbor correctness.** Searching only the query's cell misses closer drivers just across a boundary. Correct ring expansion: scan ring r = 0, 1, 2, ...; any unscanned point is at least `r x min(cell_h, cell_w(lat))` away (the minimum of the cell's height and its width at the highest latitude in the ring), so stop when the k-th best distance is under that bound. This is what the snippet implements and checks against brute force. Straight-line distance is a prefilter: a driver 300 m away across a river may be 6 km by road, so take the top 10 by straight line and rank the top few by ETA from the routing service.

**Matching: greedy vs batched.** Greedy (each request takes the nearest free driver) is simple and low-latency but can be globally poor: request A grabs the driver that was the only good option for B. Batched matching collects requests in a window (~2 s), builds a bipartite graph (edge weight = ETA or ETA plus a penalty for driver idle time) and solves minimum-cost assignment: Hungarian is O(n^3) in the batch size, fine for a city cell with tens to a few hundred requests per window; larger batches use auction or greedy-with-repair. Cost: up to 2 s added wait, so adaptive windows (shorter when supply is plentiful) are common. Measure total pickup ETA of both strategies on the same synthetic trace; the typical gain is a few percent to a few tens of percent in tight-supply cells (approximate; it depends on supply ratio, which is why you measure).

**No double dispatch.** Driver state `AVAILABLE -> OFFERED(offer_id, expires_at) -> ACCEPTED/ON_TRIP -> AVAILABLE` is a compare-and-set in a store with atomic conditional update (Redis Lua script or a conditional row update): `SET state=OFFERED WHERE state=AVAILABLE`. Two concurrent matchers choosing the same driver: one CAS wins, the other moves to its next candidate. Offers carry a 10-15 s TTL; accept does `WHERE offer_id=$1 AND state=OFFERED AND now()<expires_at`. A late accept (after expiry, after the driver was re-offered) gets 409, not a second trip.

**Surge as a control loop.** Per H3 cell (resolution 7-8) and 60 s tick: demand = open requests in the last 2 min, supply = available drivers now, ratio r = demand / max(supply, 1). Raw multiplier `m = 1` if `r <= 1` else `min(m_max, 1 + k(r - 1))` with e.g. k=0.5, m_max=3.0 (design parameters, not any company's published values). Then smooth: spatial (average with ring-1 neighbors, so a border does not flip prices block to block), temporal EWMA `m_t = a*raw + (1-a)*m_{t-1}` with a=0.3, and a slew limit of 0.2 per tick. Without smoothing the loop oscillates: higher price reduces demand and attracts drivers *with a delay of minutes*, so a controller reacting instantly overshoots, drops price, then repeats (classic delayed-feedback oscillation). Prices are locked per quote (`valid_until` 2-5 min) so the rider sees what they pay, and surge snapshots are stored so every fare is explainable and auditable.

### 3.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Geo shard crashes | Nearby returns empty for one city | Query empty-rate, shard heartbeat | Hot standby fed by the same stream; or rebuild in ~8 s from live updates; matching retries the standby |
| Ghost drivers (app killed, phone offline) | Offers go unanswered | Offer timeout rate, location age histogram | Drop locations older than 15 s from candidates; heartbeat state |
| Double offer | Driver gets two trips | Count of drivers with 2 non-terminal offers (must be 0) | CAS on driver state; invariant query alarm |
| Event hotspot (stadium lets out) | 50x demand in one cell, shard CPU | Per-cell request rate | Split cell shard by sub-cell; rate-limit per rider; admission queue |
| Surge calculator stale | Wrong prices | Snapshot age | Use last value up to 5 min then fall back to 1.0 and alert; never block requests |
| GPS jitter/teleport | Driver jumps 5 km | Implied speed above 200 km/h | Reject updates failing a speed sanity check |
| ETA service slow | Match latency up | ETA p99 | Fall back to straight-line distance x road factor (~1.3-1.5, approximate) |
| Mobile network loss mid-trip | Gaps in breadcrumbs | Gap detector | Device buffers, uploads on reconnect, fare uses server-side meter bounds |

### 3.6 Decisions, capacity, rejected alternatives

Index in memory on dedicated shards: 250k updates/s at ~2 us each is 0.5 core, so one 8-core machine handles it; run per-region shard groups with 2 replicas for blast radius (~10-20 shards globally) not capacity. Persist nothing per location update; rejected a database per update (250k writes/s of data nobody reads after 5 s). Rejected: one global index (a single blast radius and cross-ocean latency for a local query); persistent connections per driver terminated at a stateful gateway tier (kept: that is the websocket tier, sized at ~50-100k connections per node, approximate). At 10x drivers or 1 s updates: adaptive update rates (idle drivers every 10 s, moving every 2 s), delta encoding, client-side batching.

### 3.7 Variations

1. **Shared rides (pooling).** Matching becomes a vehicle-routing problem: insertion heuristics with detour constraints (each rider's ride under 1.4x direct time), larger batch windows, and a state per vehicle that includes a route, not just a status. Surge and ETA now depend on the route.
2. **Scheduled rides.** A reservation commits future supply: a timer system (design 4) fires "start matching" 20-30 min before pickup; supply forecasting per cell/hour; penalties for driver cancellation; the driver CAS now has a future-dated state.
3. **Dense megacity or 1 s updates.** 4x update rate = 1M/s. Shard by finer cells, binary-encode with delta from last position, add dead-reckoning on the client (send only when the prediction error exceeds ~20 m), and aggregate at a regional edge before the index.

### 3.8 Lab spec (lab 15b.2: geospatial load with generated coordinates)

`sdm gen` has no coordinate generator, so derive coordinates deterministically from key traces. Seeds 1503 (updates), 1504 (queries). Driver updates: `sdm gen keys --keyspace 200000 --dist uniform --read-ratio 0 --count 5m --seed 1503 --out upd.csv`; map each key to a home point and a drifting offset with awk (home: `lat = 37.40 + (k*2654435761 % 100000)/100000*0.30`, `lon = 126.80 + (k*40503 % 100000)/100000*0.40`; drift: add `((ts_offset_ms % 1000)-500)/1e6`) and emit one path per line: `/v1/drivers/K/location?lat=..&lon=..`. Queries: `sdm gen keys --keyspace 1000 --dist zipf:1.1 --read-ratio 1 --count 1m --seed 1504` where key rank selects one of 1,000 hot pickup points (downtown skew) and emit `/v1/nearby?lat=..&lon=..&k=5`. Drive with two concurrent `sdm load http` runs (`--method PUT`/`GET`, `--path-file`, open-loop, `--report json`).

Measure: sustained updates/s, nearby p50/p99 while updates run, **recall@5 against an exact brute-force endpoint** (your service's `?exact=1` mode) over 10,000 queries, memory per driver. Sweep the cell size (geohash precision 5, 6, 7) and plot p99 and candidates scanned per query. Expected: precision too coarse scans hundreds of points per query; too fine scans many empty cells; a U-shaped latency curve with the minimum near cells holding single-digit to a few dozen drivers (approximate). Recall is exactly 1.0 with correct ring expansion and below 1.0 if you scan only the home cell.
Break it: kill the index process and time how long until nearby results recover (expect ~two update intervals); run the 1,000 requests vs 50 drivers double-dispatch test with the CAS removed and count drivers with two offers.

### 3.9 Build spec (scaled down) and rubric

Acceptance: 200k simulated drivers, 100k updates/s sustained for 10 min; `nearby k=5` p99 under 15 ms at 2k qps concurrent with updates; recall@5 of 1.0 vs brute force on 10k queries; 1,000 concurrent trip requests against 50 free drivers produce exactly 50 assignments, no driver with two active offers, every request ends in a terminal state; surge multiplier for a cell with synthetic 4:1 demand:supply is within [1.0, 3.0], monotonic in the ratio, and moves by at most 0.2 per tick; killing the index and restarting recovers nearby results within 10 s without restoring from disk.

**Rubric focus:** recognizing the index is 100 MB so sharding is for blast radius; ring-expansion stopping bound; CAS on driver state; surge as a smoothed delayed-feedback loop, quote lock, and the stale-surge fallback; ETA vs straight-line.

---
## 4. Design 3: Video upload and streaming pipeline (transcoding and CDN)

### 4.1 Requirements, estimation, API

Functional: creators upload large video files (resumable); the system validates, transcodes into an adaptive-bitrate ladder, publishes; viewers stream with seeking and quality switching.

Non-functional: 500k uploads/day (5.8/s avg, ~17/s peak), average source 8 min and 150 MB; upload succeeds despite mid-transfer network loss; **time to first playable rendition p95 under 3 min for an 8-min video**; playback start p95 under 2 s, rebuffer ratio under 0.5% (approximate target); durability of originals 11 nines is an object-store property, our job is never to lose the *reference*; 99.95% playback availability.

Estimation. Ingress: 500k x 150 MB = 75 TB/day = 0.87 GB/s avg, 2.6 GB/s (21 Gbit/s) at 3x peak. Derived renditions (say 240p to 1080p, 5 rungs) total ~1.0-1.5x the source bytes with modern codecs (approximate, content-dependent): ~100 TB/day, ~36 PB/year plus 27 PB of originals. Compute: 4M video-minutes/day at ~4 core-minutes per video-minute for the full ladder (approximate; codec and preset dependent, measure with your encoder) = 16M core-min/day = ~11k cores average, ~33k at peak unless the queue absorbs the peak. Delivery: 200M views/day x 6 min x 2.5 Mbps average = 22.5 PB/day = 260 GB/s = 2.1 Tbit/s average, ~6.3 Tbit/s peak; at a 97% CDN offload, origin sees ~190 Gbit/s at peak. Segment requests: 1M concurrent streams x one 4 s segment per 4 s = 250k req/s at the edge.

```
POST /v1/uploads            {size, content_type, sha256?}  -> {upload_id, part_size, urls[]}
PUT  <presigned part url>   (bytes; Content-MD5 or checksum header)  -> ETag
GET  /v1/uploads/{id}       -> {parts_received[]}          (resume)
POST /v1/uploads/{id}/complete {parts:[{n,etag}]}          -> 202 {video_id}
GET  /v1/videos/{id}/master.m3u8 (HLS) | manifest.mpd (DASH)
```

### 4.2 Data model

```mermaid
erDiagram
    USER ||--o{ VIDEO : uploads
    VIDEO ||--o{ UPLOAD_SESSION : via
    UPLOAD_SESSION ||--o{ UPLOAD_PART : contains
    VIDEO ||--o{ TRANSCODE_JOB : processed_by
    TRANSCODE_JOB ||--o{ CHUNK_TASK : split_into
    VIDEO ||--o{ RENDITION : produces
    VIDEO {
        uuid video_id PK
        bigint owner_id FK
        text state "uploading processing ready rejected failed"
        int duration_ms
        text source_key
        timestamptz created_at
    }
    UPLOAD_PART {
        uuid upload_id PK
        int part_no PK
        bigint size
        text etag
    }
    TRANSCODE_JOB {
        uuid job_id PK
        uuid video_id FK
        text profile
        text state
        int attempts
    }
    CHUNK_TASK {
        uuid job_id PK
        int chunk_no PK
        int rendition
        text state
        text output_key "deterministic: video/rendition/chunk"
    }
    RENDITION {
        uuid video_id PK
        text label PK "240p 360p 720p 1080p"
        int bitrate_kbps
        text manifest_key
        text state
    }
```

Object keys are deterministic (`{video_id}/{rendition}/{chunk_no}.m4s`) so a retried task overwrites its own output: idempotent by construction. Metadata lives in a relational store (small); bytes live in object storage.

### 4.3 Architecture

```mermaid
flowchart LR
    C[Client] -->|multipart, resumable| OS[(Object store: originals)]
    C --> API[Upload API]
    API --> DB[(Metadata DB)]
    OS -->|completed event| Q[[Queue]]
    Q --> V[Validator: probe, virus, policy]
    V --> SP[Splitter at keyframes]
    SP --> T[Transcode workers, N parallel]
    T --> ST[Stitch + package HLS/DASH]
    ST --> ORS[(Object store: renditions)]
    ST --> DB
    ORS --> SH[Origin shield]
    SH --> E[Edge PoPs]
    E --> P[Player, ABR]
```

### 4.4 Deep dives

**Resumable upload.** Do not stream a 150 MB file through the API tier. Presigned multipart upload straight to the object store; S3-style limits are parts of 5 MiB to 5 GiB and at most 10,000 parts, so part size = max(8 MiB, size/10,000). The client uploads parts in parallel (4-6 connections) with per-part checksums, and after a disconnect asks "which parts do you have?" and sends only the missing ones. Completion is one idempotent call. Abandoned sessions are garbage collected after 24-48 h (lifecycle rule), else orphaned parts bill forever.

**Parallel transcoding and Amdahl.** Splitting a video at keyframe (GOP) boundaries into chunks of 10-30 s and transcoding chunks on separate workers gives wall time `T = T_probe + T_split + ceil(C/W) x t_chunk + T_stitch + T_package`, with C chunks and W free workers. With C=32 chunks of 15 s on an 8-min video, t_chunk = 20 s for one rendition, and W>=32: T ~ 5 + 3 + 20 + 4 + 3 = 35 s, versus a serial 8 min x ~1x realtime = ~480 s: a 14x speedup, not 32x, because the serial parts (probe, split, stitch, package) and the slowest chunk dominate. Chunk boundaries must be at keyframes or you re-encode with visible seams; rate control across chunks needs the same target bitrate so quality does not pulse at the seams.

**The DAG and its failures.** Job graph: probe -> split -> {chunk x rendition} -> per-rendition stitch -> package -> publish. Each task is idempotent (deterministic output keys), retried with backoff up to 3 times, with a timeout of ~(3 x expected) based on duration. A "poison" video (corrupt stream that crashes the encoder) hits the attempt cap and goes to a dead-letter state with the artifact kept for debugging; the video becomes `failed`, not retried forever, and the uploader is told. **Progressive publish:** publish the lowest rung (360p) as soon as it is stitched and add higher rungs when ready; the manifest is regenerated per added rendition (a manifest is the only mutable object; media segments are immutable).

**Segments, manifests, ABR.** HLS (RFC 8216) and DASH both serve a manifest listing renditions and per-rendition segment URLs. Segment length trades startup and switch agility against efficiency: 2 s segments switch quality fast but force a keyframe every 2 s (lower compression efficiency, more requests: 2x the request rate of 4 s segments); 4-6 s is a common middle (approximate). The player measures throughput and buffer and picks a rung each segment; the ladder spacing (e.g. 1.5-2x bitrate between rungs) decides how often it oscillates. Bytes per segment: 4 s x 2.5 Mbps = 1.25 MB.

**CDN hierarchy and the long tail.** Video popularity is Zipf-like with a long tail: the head (a few percent of titles) takes most traffic and caches nearly perfectly at the edge; the tail has hit ratios near zero and pushes to origin. A mid-tier regional cache and an **origin shield** (one designated cache tier per region so a tail object is fetched from origin once, not once per edge) cut origin load: if edge hit is 85%, regional 70% of the remainder and shield 50% of that, origin sees 0.15 x 0.30 x 0.50 = 2.25% of requests. Cache segments by URL with long TTL (immutable content); the manifest of a *live or in-progress* title gets a short TTL (seconds). Range requests for progressive MP4 should be aligned to slices (1-2 MB) so cache keys do not fragment.

**Cold storage economics.** Originals are required to re-encode when a better codec arrives; keep them in a colder tier after 30 days. Rarely watched renditions can be dropped and regenerated on demand ("just-in-time transcoding" trades latency on the first view for storage); decide with a per-title watch count threshold.

### 4.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Client disconnect mid-upload | Partial object | Session age, part count | Resume by part listing; lifecycle abort of stale sessions |
| Transcode worker dies | Chunk missing | Task heartbeat timeout | Re-queue; deterministic key means retry is safe |
| Poison input | Repeated crashes | Attempt counter at cap | Dead-letter, mark failed, quarantine artifact |
| Queue backlog at peak | Time-to-playable grows | Oldest-message age vs SLO | Autoscale on backlog-age, priority lane for short videos and for partners |
| Manifest points to missing segment | Player 404 in mid-stream | Segment 404 rate by title | Publish manifest only after segments verified; immutable segments |
| Viral video | Origin egress spike, one shield node hot | Per-object request rate | Request collapsing at shield, replicate hot object to multiple shield nodes, pre-push to edges |
| CDN region outage | Latency rise, errors | RUM (real-user monitoring) error rate | Multi-CDN or DNS steering with health checks; clients retry the alternate base URL |
| Copyright/abuse match late | Takedown required | Fingerprint job result | Pre-publish gate for new accounts; post-publish takedown purges manifests and edge caches |

### 4.6 Decisions, capacity, rejected alternatives

Object storage for bytes, relational metadata, queue-driven workers: all independent scaling axes. Capacity: ~11k average and ~33k peak cores of encoder time is the dominant cost after egress, so spot or preemptible capacity with idempotent tasks is the natural fit (a preempted worker costs one retried chunk). Rejected: transcoding in the upload request path (couples latency and failure); one monolithic encode per rendition (no parallelism, a crash restarts everything); proxying bytes through application servers (28 Gbit/s average through the API tier for no benefit). At 10x: per-title adaptive ladders (more compute for lower bitrate), a second CDN, regional upload endpoints to shorten the first mile.

### 4.7 Variations

1. **Live streaming.** Segments are produced in real time; the glass-to-glass latency budget (10-30 s for HLS with 4-6 s segments; ~3-5 s with low-latency chunked variants, approximate) removes the luxury of parallel offline transcoding; encoders are stateful per stream and need failover with a redundant ingest; manifests are mutable and short-TTL, so manifest requests dominate the CDN.
2. **DRM and per-viewer authorization.** Segments are encrypted with keys served by a license service; the CDN still caches the (encrypted) segments, but token-authenticated URLs must not fragment the cache key (strip the token from the key, validate at the edge).
3. **Upload from mobile in bad networks.** Smaller parts (2 MiB), more retries, background upload, content-based dedupe (skip bytes already seen), and client-side pre-compression; the SLO shifts from throughput to completion rate.

### 4.8 Lab spec (lab 15b.3: resumable upload, parallel pipeline, segment cache)

Seeds 1505 (popularity), 1506 (faults). Stack: `infra/compose/minio.yml` (S3 API on 9000), `kafka.yml` for the task queue, `nginx.yml` pattern for an edge cache. Part A, upload: write a client that uploads a generated 200 MB file in 8 MiB parts to MinIO through `sdm proxy --listen :9100 --upstream localhost:9000` and, during the transfer, `POST /faults` with `after_bytes_close` set to 3 MB so connections are cut mid-part; the client must resume and finish; verify with an object checksum. Part B, pipeline: simulate transcoding with worker processes that burn `cpu_ms` per chunk (a busy loop, or point them at an `sdm backend` whose `cpu_ms` you set through `POST /__admin/config`); fan out 32 chunk tasks and measure wall time for W = 1, 4, 8, 16, 32, then compare to the formula. Part C, delivery: `sdm gen keys --keyspace 200000 --dist zipf:0.9 --read-ratio 1 --count 10m --seed 1505 --out segs.csv`, then `sdm sim cache --policy lru --capacity 1000 --trace segs.csv --sweep "1000,5000,20000,100000"` to get the hit-ratio curve for the edge; chain two cache tiers (feed the miss stream of the first as the trace of the second) to verify the product-of-misses formula.
Expected: wall time follows the formula until W exceeds C or the serial parts dominate (speedup flattens near 8-14x for these parameters); the hit-ratio curve is concave with diminishing returns beyond the head.
Break it: kill a worker holding a chunk and confirm the job completes with the same output checksum (`sdm util checksum` over the output listing) as an uninterrupted run; enqueue a poison chunk that always crashes and confirm dead-lettering after 3 attempts.

### 4.9 Build spec (scaled down) and rubric

Implement upload (multipart, resumable), a 4-stage pipeline with parallel chunk tasks, HLS-style manifest generation (text files are enough; "transcoding" may be a deterministic byte transform), and an edge cache with request collapsing. Acceptance: 100 concurrent uploads of 100 MB with injected disconnects all complete with correct checksums; pipeline speedup at W=16 is at least 8x vs W=1 on the synthetic workload; killing 20% of workers at random leaves every video `ready` with output checksums identical to a fault-free run; edge cache with 1% of the catalog capacity reaches at least 70% hit ratio on a Zipf(0.9) trace (measure; approximate) and 1,000 simultaneous requests for one cold segment cause exactly one origin fetch.

**Rubric focus:** uploads bypass the API tier; the Amdahl-limited speedup arithmetic; idempotent deterministic outputs; the poison-message path; origin-shield arithmetic; immutable segments vs mutable manifests.

---

## 5. Design 4: Distributed job scheduler and workflow engine

### 5.1 Requirements, estimation, API

Functional: schedule one-off delayed jobs and cron-style recurring jobs; run DAG workflows with dependencies, retries and timeouts; query run history; pause, cancel, backfill. Non-functional: 10M defined jobs, ~1 run/hour average (2.8k fires/s average) but **cron clustering**: assume 10% fire within the 60 s after each hour boundary = 1M/60 s = 17k fires/s, design for 20k/s; trigger lateness (scheduled time to handed to a worker) p99 under 1 s; **no lost runs** across any single node failure; at-least-once execution with an idempotency key per run; a run is not executed concurrently by two workers *unless a lease was lost* (and then stale writes are rejected by fencing). Non-goals: the job payloads' own compute, exactly-once effects (the job's job, with our help).

```
POST /v1/jobs          {schedule: "cron:0 * * * *" | "at:2026-01-01T00:00:00Z", payload, retry:{max,backoff}, timeout, misfire:"fire_once|skip|fire_all"}
POST /v1/workflows     {tasks:[{id, deps:[...], timeout, retry}]}
POST /v1/runs/{id}/heartbeat   {lease_token}        -> 200 | 409 lease lost
POST /v1/runs/{id}/complete    {lease_token, result}-> 200 | 409 stale token
```

### 5.2 Data model

```mermaid
erDiagram
    JOB ||--o{ JOB_RUN : fires
    JOB_RUN ||--o{ TASK_RUN : expands_to
    TASK_RUN ||--o{ TASK_DEP : depends
    WORKER ||--o{ TASK_RUN : holds_lease
    JOB {
        bigint job_id PK
        int partition "hash(job_id) mod 64"
        text schedule
        timestamptz next_fire_at "indexed"
        text misfire_policy
        bool enabled
    }
    JOB_RUN {
        uuid run_id PK "job_id plus scheduled_for, unique"
        bigint job_id FK
        timestamptz scheduled_for
        text state
        int attempt
    }
    TASK_RUN {
        uuid task_run_id PK
        uuid run_id FK
        text task_id
        int pending_deps
        text state
        text lease_owner
        timestamptz lease_expires_at
        bigint fencing_token
    }
    TASK_DEP {
        uuid run_id PK
        text upstream PK
        text downstream PK
    }
    WORKER {
        text worker_id PK
        timestamptz last_heartbeat
    }
```

`UNIQUE (job_id, scheduled_for)` makes "fire the 10:00 run" idempotent: two dispatchers racing to materialize it, the second insert conflicts and is dropped.

### 5.3 Architecture

```mermaid
flowchart LR
    API[API] --> DB[(Job store: partitioned Postgres)]
    DB --> D1[Dispatcher, owns partitions 0-15]
    DB --> D2[Dispatcher, owns 16-31]
    D1 -->|due runs| Q[[Ready queue]]
    D2 --> Q
    L[Lease manager: etcd or DB rows] --- D1
    L --- D2
    Q --> W[Workers]
    W -->|heartbeat, complete + fencing token| DB
    W --> EFF[(Side effects, check token)]
```

### 5.4 Deep dives

**Finding due jobs.** Index `(partition, next_fire_at)`, filtered to enabled jobs. A dispatcher loops: `SELECT job_id FROM job WHERE partition = ANY($mine) AND next_fire_at <= now() ORDER BY next_fire_at LIMIT 1000 FOR UPDATE SKIP LOCKED`, inserts the runs, advances `next_fire_at` to the next cron instant, commits. `SKIP LOCKED` lets several dispatchers pull disjoint batches without blocking. A batch of 1,000 per transaction is ~20-50 ms, so one dispatcher moves ~20-50k jobs/s (approximate); 20k/s is feasible with a few dispatchers and the index scan is O(batch). In memory, a **look-ahead window** helps: load jobs due in the next 5 minutes into a per-partition timer structure (a min-heap, O(log n) per op, ~17 comparisons for 150k timers; or hierarchical timing wheels, O(1) per op, Varghese and Lauck 1987) and refill every minute; the database stays the source of truth and the memory copy is disposable.

**Cron clustering and jitter.** Users write `0 * * * *`, so load is a spike at :00, not a smooth rate. Mitigations: per-tenant fair queues and rate caps; offering a `jitter` option (spread across 0-60 s) and defaulting it for jobs that declare they do not need exact-second start; capacity for the spike, not the average.

**Leases and fencing.** A worker takes a run by `UPDATE ... SET lease_owner=$w, lease_expires_at=now()+30s, fencing_token=fencing_token+1 WHERE state='ready' OR (state='running' AND lease_expires_at < now())`, returning the token. It heartbeats every 10 s. If it stalls (GC pause, VM freeze, network partition) for longer than 30 s, the run is re-leased with a higher token. The stalled worker wakes up believing it still owns the run. Counter-example without fencing: attempt 1 pauses 40 s, attempt 2 finishes and writes the result, attempt 1 resumes and overwrites it (or double-charges). With fencing the downstream write carries the token and the resource rejects any token lower than the highest it has seen (`UPDATE ... WHERE last_token <= $token`). The lease alone cannot prevent this because the stale holder cannot know it is stale (Kleppmann, *Designing Data-Intensive Applications*, chapter 8). Hence the contract: at-least-once with idempotent effects keyed by `run_id`, plus fencing where the effect cannot be idempotent.

**Dispatcher ownership.** 64 partitions, each owned by one dispatcher at a time via a lease in etcd or a DB row; ownership changes bump an epoch included in every claim, and the `SKIP LOCKED` batch is still the safety net if two dispatchers briefly both think they own a partition (the unique `(job_id, scheduled_for)` makes double materialization harmless).

**Misfires.** After an outage of one hour, a `*/5 * * * *` job has 12 missed instants. Policy decides: `skip` (monitoring ticks), `fire_once` (sync jobs: run once now), `fire_all` (billing windows: each instant must run, in order). Store the policy; implement catch-up with a bounded rate so recovery does not become the next outage.

**Workflow DAGs.** Each task has `pending_deps` initialized to its in-degree. When an upstream task completes, in the *same transaction* that records completion (guarded by `state='running' AND fencing_token=$t`), run `UPDATE task_run SET pending_deps = pending_deps - 1 WHERE run_id=$r AND task_id IN (downstreams) RETURNING task_id, pending_deps` and enqueue those that reach 0. Because completion is conditional on state, a duplicate completion decrements nothing. A failed task with exhausted retries marks the run failed and cancels downstream tasks. **Durable execution** engines (Cadence, Temporal) take a different route for complex logic: the workflow code is deterministic, every external step is recorded in an event history, and recovery replays the history to rebuild in-memory state; the price is determinism constraints on workflow code (no direct clocks, randomness or I/O), the benefit is arbitrarily complex control flow without hand-built state machines.

### 5.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Worker dies mid-run | Run stuck running | Lease expiry | Re-lease with new token, attempt+1 |
| Worker pauses, then resumes (zombie) | Duplicate or overwritten result | Stale-token 409 rate | Fencing token checked on completion and at the effect |
| Dispatcher dies | Lateness grows for its partitions | Per-partition oldest-due age | Lease expires, another dispatcher takes the partition; look-ahead window reloads |
| DB failover | Few seconds of claims failing | Claim error rate | Retries; claims are idempotent; RPO: runs materialized after the last replicated commit are re-derived from `next_fire_at` |
| Top-of-hour spike | Lateness p99 above 1 s | Ready-queue depth, lateness histogram | Pre-provisioned dispatchers, batch claims, jitter, per-tenant caps |
| Noisy tenant | Others starved | Per-tenant lateness | Weighted fair queuing, per-tenant concurrency limits |
| Clock skew between dispatchers | Early or late fires | Skew vs NTP | Use DB `now()` as the single clock for due decisions |
| Retry storm | Downstream overload | Retries per minute | Exponential backoff with jitter, retry budgets, circuit breakers |

### 5.6 Decisions, capacity, rejected alternatives

Postgres partitions and `SKIP LOCKED` for the queue/store: transactional and simple at 20k/s; the next step is partitioning the store by `partition` across several databases. Rejected: in-memory timers only (state lost on crash, and a missed run is exactly the failure users notice); a message broker with delayed messages as the only store (long delays and cancellation are awkward, no queryable state); a single leader scheduler (a throughput and availability ceiling). Capacity: 20k/s with ~25 ms per 1,000-batch means ~0.5 dispatcher-seconds per second, so 4 dispatchers give 8x headroom; workers sized by job runtime x rate (Little's law: 20k jobs/s at 200 ms = 4,000 concurrent).

### 5.7 Variations

1. **Exactly-once effects (payouts, billing).** Make the job's database effect part of the job transaction, or write the run's effect into an outbox in the same transaction as the completion; downstream consumers dedupe on `run_id`. For external side effects require the callee's idempotency key to be `run_id`.
2. **Billions of far-future timers (delayed messages, 90-day reminders).** Keep only the next window in memory and everything else in an LSM or sorted store keyed `(fire_time, id)`; a mover job promotes the next window; a hierarchical timing wheel maps naturally to tiers (seconds, minutes, hours, days).
3. **Multi-tenant SaaS fairness.** A tenant submitting 10M jobs at :00 must not delay others: per-tenant token buckets at admission, weighted fair queuing at dispatch, concurrency quotas, and per-tenant shuffle shards of workers so a poisonous job class takes down a slice, not the fleet.

### 5.8 Lab spec (lab 15b.4: due-time bursts, lease loss, fencing)

Seed 1507. Generate 5M due times with a burst: `sdm gen events --count 5m --rate-per-sec 20000 --burst "at=30s,len=10s,x=10" --seed 1507 --format csv --out due.csv`; use `ts` as each job's scheduled time shifted to start at `now()+30 s`, `user_id` as the job id. Load into Postgres (`COPY`), build the dispatcher and workers (any language), and have workers record `dispatched_at` and `finished_at`. Lateness = dispatched_at - scheduled_for. Run 1, 2, 4 dispatchers and measure p50/p99 lateness during the burst, claims per second per dispatcher, and the count of dispatches per job (must be 1 with no failures).
Expected: lateness stays near the batch interval while capacity exceeds the burst and then grows linearly with backlog when it does not (you can read backlog age directly); more dispatchers scale claim throughput until the DB write rate is the limit.
Break it: (1) `kill -9` a dispatcher mid-burst: every job still dispatched at least once and `sdm util checksum` of the dispatched job-id list equals that of the input list after deduplication; (2) `kill -STOP` a worker for longer than the lease, then `kill -CONT`: its late completion must receive 409 (fencing) and the effect table must hold the result of the second attempt only; (3) skew one dispatcher's local clock by 30 s (or have it use `now()+30s`) and observe early fires, then switch to DB time.

### 5.9 Build spec (scaled down) and rubric

Acceptance: 5M one-off jobs, 20k/s burst for 10 s, 4 dispatchers: p99 lateness under 1 s during the burst on a laptop-class Postgres (approximate; report what you measure and why); three random `kill -9` events lose 0 jobs; with an idempotent worker, 0 duplicate effects; in the SIGSTOP test 100% of stale-token completions are rejected; a 5-task diamond DAG with random task failures (30%) and 3 retries reaches a terminal state exactly once per task under 50 concurrent runs; misfire policy `fire_all` after a 10 min dispatcher outage produces every missed instant exactly once, in order.

**Rubric focus:** `SKIP LOCKED` or equivalent for disjoint claiming; unique `(job, scheduled_for)`; lease plus fencing with the zombie counter-example; DB time as the one clock; cron clustering; at-least-once plus idempotency, not "exactly once".

---

## 6. Design 5: Search autocomplete and web crawler

Two related infrastructure designs in one section: the crawler fills the corpus, the autocomplete serves a slice of search behaviour.

### 6.1 Requirements and estimation

**Autocomplete.** Functional: given a prefix, return the 10 best completions, ranked by popularity with recency, filtered for abuse. Non-functional: 500M searches/day, ~4 prefix requests per search after client debounce = 2B requests/day = 23k/s average, ~70k/s peak; server p99 under 50 ms (the whole interaction must beat ~100-150 ms to feel instant); suggestions at most 1 h stale (15 min for trending); blocklist changes effective within 1 min. Data: 100M distinct queries kept (count at least 5) x 25 B = 2.5 GB of strings; with index structure ~10-20 GB (approximate), so it fits in memory on one machine and **sharding is for throughput, not capacity**.

**Crawler.** Functional: discover, fetch, parse, dedupe and store pages, respecting robots.txt and per-host politeness, recrawling by change rate. Non-functional: 1B pages/day = 11.6k pages/s, average 100 KB = 100 TB/day = 1.16 GB/s = 9.3 Gbit/s ingress; politeness: at most 1 request/s per host.
Derived constraint: with at most 1 request/s per host, sustaining 11.6k pages/s needs **at least 11.6k distinct hosts in rotation at all times**; a frontier dominated by a few huge hosts cannot reach the target no matter how many threads exist. Discovered links: ~50 outlinks per page x 1B = 50B link checks/day = 580k dedupe lookups/s. DNS: up to 11.6k lookups/s without caching.

```
GET /v1/suggest?q=ne&k=10&lang=en          -> {suggestions:[{text, score}]}  Cache-Control: max-age=300
internal: crawler frontier  lease(host, n) -> urls ; report(url, status, links[], content_hash)
```

### 6.2 Data model (crawler)

```mermaid
erDiagram
    HOST ||--o{ URL : contains
    URL ||--o{ FETCH_RECORD : fetched_as
    FETCH_RECORD }o--|| DOCUMENT : yields
    HOST {
        text host PK
        timestamptz next_allowed_at
        int crawl_delay_ms
        timestamptz robots_fetched_at
        text robots_rules
    }
    URL {
        char16 url_hash PK
        text url
        text host FK
        int priority
        int depth
        timestamptz next_fetch_at
        float change_rate
    }
    FETCH_RECORD {
        char16 url_hash PK
        timestamptz fetched_at PK
        int status
        char16 content_hash
        int size_bytes
    }
    DOCUMENT {
        char16 content_hash PK
        char8 simhash
        text blob_key
    }
```

### 6.3 Architecture

```mermaid
flowchart LR
    subgraph Autocomplete
      QL[Query logs] --> AGG[Hourly aggregate with decay]
      AGG --> BLD[Build immutable index]
      BLD --> SS[Suggest servers: mmap and swap]
      TR[Trending overlay, count-min sketch] --> SS
      CDN[CDN keyed by prefix] --> SS
    end
    subgraph Crawler
      FR["Frontier: priority queues, then per-host queues, then heap by next_allowed_at"] --> F[Fetchers]
      F --> DNS[Caching resolver]
      F --> P[Parser + link extractor]
      P --> SEEN{URL seen? Bloom + exact}
      SEEN -->|new| FR
      P --> DUP{Content simhash near-dup?}
      DUP -->|unique| ST[(Document store)]
    end
```

### 6.4 Deep dives

**Autocomplete data structure.**

| Structure | Lookup | Memory | Update | Notes |
|---|---|---|---|---|
| Trie with top-k stored at every node | O(prefix length + k) | Highest: k ids per node, ~3-4 nodes per string after path compression (approximate) | Rebuild or patch many ancestors | Fastest reads; pointer chasing |
| Sorted array + binary search + range-max index | O(log N + k log k): find the prefix range [lo,hi), take the top k by score with a range-max structure and a small heap | Strings plus a sparse table of 17 ints per entry or a segment tree | Immutable rebuild | Compact, cache-friendly, simple to mmap |
| FST (finite-state transducer) | O(prefix length) | Smallest: shared prefixes and suffixes | Immutable rebuild | The structure behind Lucene's completion suggester |
| Edge n-gram inverted index (Elasticsearch) | Posting lists intersect | Large index | Near-real-time | Gives mid-string matching and typo tolerance at higher cost |

Chosen: immutable sorted array + range-max (or FST), rebuilt hourly and swapped atomically (map the new file, swap a pointer, unmap the old after in-flight requests drain). Immutability removes locking on a 70k/s read path.

**Ranking.** `score = decayed count`: `s_t = s_{t-dt} x 2^(-dt/h) + events`, with half-life h = 7 days for the stable index and h = 1 hour for a small trending overlay maintained in memory from the last 15 minutes of logs (approximate heavy hitters with a count-min sketch plus a heap, Cormode and Muthukrishnan 2005). Merge at serve time: take the top candidates from both, rescore `a x stable + b x trending`. Blocklist is applied at serve time (instant) and at build time (permanent).

**Caching by prefix.** Prefix popularity is extremely skewed: 1-2 character prefixes see a large share of traffic. CDN-cache `/suggest?q=ne` with a 5 min TTL. Expect a large hit ratio (80%+ is plausible; approximate, measure with `sdm sim cache`), so origin servers see maybe 10-15k/s peak: 3-4 replicas, each ~20-50k lookups/s (approximate).

**Crawler frontier (Mercator-style, Heydon and Najork 1999).** Front queues by priority (page importance, freshness); a selector moves URLs into **back queues, one per host**, and a min-heap keyed by each host's `next_allowed_at` picks the next host; after a fetch, the host's next time = now + max(1 s, 10 x last fetch duration) (a Mercator heuristic that backs off for slow servers). All URLs of one host live on one crawler node (shard by `hash(host)`), so politeness needs no distributed coordination.

**Deduplication.** URL-seen: canonicalize (lowercase host, strip fragment, sort/strip tracking parameters, resolve `..`), then test in a Bloom filter: 10B known URLs at 1% false positives needs 9.6 bits each = 96 Gbit = 12 GB, sharded by host (a false positive means a new URL is wrongly considered seen and skipped; at 1% acceptable, at 0.1% needs 14.4 bits). Content-seen: exact hash for byte-identical pages and 64-bit **SimHash** (Charikar 2002) for near-duplicates: two pages are near-duplicates if Hamming distance is 3 or less, as Manku, Jain and Das Sarma used for 8B pages (2007). Treat the Bloom filter as a cache in front of an exact store, not a source of truth.

**Spider traps and robots.** Infinite calendars, session-id parameters and soft 404s generate unbounded URLs: cap URLs and depth per host, cap URL length, detect repeating path segments, score hosts by duplicate rate. robots.txt (RFC 9309) is fetched per host and cached, typically no longer than 24 h; a 5xx on robots.txt means "assume disallow all for now", a 4xx means "no restrictions". Recrawl scheduling: estimate each page's change rate from its fetch history and revisit proportionally to it with diminishing returns (Cho and Garcia-Molina 2003), rather than a flat interval.

### 6.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Bad index build (empty or corrupt) | Suggestions vanish | Build validation: entry count within 20% of previous, sample queries | Atomic swap only after validation; keep previous snapshot; rollback by pointer |
| Offensive suggestion trending | Reputation incident | Reports, classifier | Serve-time blocklist, trending overlay threshold and human-reviewed list for sensitive terms |
| Hot prefix after news event | Replica CPU | Per-prefix QPS | Short-TTL CDN entry; local in-process cache |
| Crawler hammers a host | Complaints, IP blocked | Per-host request rate histogram | Heap-driven scheduler is the only fetch path; global rate limiter; honor 429/503 Retry-After |
| DNS slow or failing | Fetch rate drops | DNS latency | Local caching resolvers, pre-resolution, negative cache |
| Frontier node dies | Its hosts stall | Per-shard throughput | Replicated frontier state or rebuild from the URL store; hosts reassigned by consistent hashing |
| Trap site | One host eats the budget | Per-host page count vs cap | Host quotas, URL pattern detectors |
| Bloom filter saturates | False-positive rate climbs | Fill ratio | Size for 2x expected, rotate generations |

### 6.6 Decisions and capacity

Autocomplete: 4 replicas x ~20 GB RAM is enough; nothing to shard but the build job, which is a batch aggregation over ~500M log lines/day. Crawler: 11.6k pages/s at ~200 pages/s per fetcher node (approximate, bound by connections and parsing) needs ~60 fetcher nodes, 9.3 Gbit/s bandwidth, ~100 TB/day of storage growth (compressed 3-4x). Rejected: a trie in a relational table (`LIKE 'ne%'` hits an index but cannot rank top-k without scanning the range); real-time index updates per query (write amplification for sub-hour freshness nobody needs; use the overlay instead); a global crawl queue in a database (the per-host timing heap is the actual hot structure).

### 6.7 Variations

1. **Personalized and fresh suggestions.** Merge the user's last 20 queries client-side, plus a streaming overlay refreshed every minute for breaking events; cache keys now include a segment, cutting CDN hit ratio, so only personalize the top slots.
2. **Typo tolerance and multilingual.** Levenshtein-automaton search (edit distance at most 2) over the FST or a symmetric-delete index (precompute deletions of each term); CJK needs tokenization and pinyin/romanization variants; per-language indices.
3. **JavaScript-rendering crawler.** Headless-browser rendering costs on the order of 10-50x the CPU of a plain fetch (approximate), so the pipeline renders only pages whose raw HTML has little text but many scripts (a cheap classifier), cutting effective crawl rate from 11.6k/s to hundreds/s unless fleet size grows proportionally.

### 6.8 Lab spec (lab 15b.5: prefix index vs trie; polite crawl)

Seeds 1508, 1509. **Autocomplete:** `sdm gen products --count 1m --seed 1508 --format csv --out p.csv` supplies 1M title strings as the query universe; `sdm gen keys --keyspace 1000000 --dist zipf:1.0 --read-ratio 1 --count 20m --seed 1509 --out q.csv` is the query-popularity trace (key = rank into the title list). Aggregate counts (`sort | uniq -c`), build (a) a top-k trie and (b) a sorted array with range-max; measure build time, resident memory, and lookup p50/p99 in a single-threaded in-process benchmark over the prefix workload (every prefix of length 1-6 of each sampled query). Verify top-10 against brute force on 10,000 random prefixes. Convert the prefix workload to a key trace and run `sdm sim cache --policy lru --capacity N --sweep` to estimate CDN hit ratio per capacity.
**Crawler:** treat `sdm gen graph --users 1000000 --avg-follows 20 --followee-skew zipf:1.1 --seed 1508` as the link graph (follower = source page, followee = target), host = `page_id mod 200`. Start 200 `sdm backend` instances (ports 8100-8299, `latency_ms` const 50) and have the crawler "fetch" a page by `GET /work?ms=0` on its host's port. Log every fetch time per host; compute the minimum gap per host with `sdm util histogram`.
Expected: trie reads fastest, array uses several times less memory; the hit-ratio curve rises steeply for the first few thousand prefixes; zero politeness violations (all gaps above the configured delay) and throughput near `hosts / delay` (200 hosts at 1 s gap is about 200 pages/s) when the frontier has enough hosts.
Break it: seed one huge host (80% of links) and watch throughput collapse to 1 page/s for that host while the rest idle, then fix with a per-host cap and back-queue selection; kill the crawler and restart from the persisted frontier, counting refetched pages.

### 6.9 Build spec (scaled down) and rubric

Autocomplete acceptance: 5M-query index, top-10 identical to brute force for 10k random prefixes, in-process lookup p99 under 100 microseconds and service p99 under 5 ms at 5k qps (approximate; hardware-dependent), a hot swap of a new index under load with zero failed requests, blocklist effective within 60 s. Crawler acceptance: 200 simulated hosts, 1M-page graph, zero per-host gaps below the delay, throughput at least 90% of `hosts / delay`, no URL fetched twice in a clean run, restart after `kill -9` refetches under 1% of pages.

**Rubric focus:** the 11.6k-hosts politeness constraint; Bloom sizing arithmetic with the false-positive consequence; immutable index with atomic swap; why sharding is for throughput not capacity (autocomplete); SimHash threshold; spider traps.

---
## 7. Design 6: Collaborative document editing (OT vs CRDT)

### 7.1 Requirements, estimation, API

Functional: many users edit one document concurrently; every replica converges; cursors and presence are visible; edits made offline merge on reconnect; version history and restore; per-document permissions. Non-functional: up to 100 editors per document (typical 1-5); local edits apply instantly, remote edits visible p99 under 200 ms same continent; **convergence**: after all operations are delivered, all replicas hold identical text; **intention preservation**: a concurrent insert lands where its author meant it; durability: an acknowledged operation survives a server crash. Non-goals: rich-text schema details, comments, import/export.

Estimation: 1M open sessions at peak, 25% actively typing, clients batch keystrokes to ~2 messages/s = 500k ops/s inbound; average 2 peers per document gives ~1M/s outbound. Per-op size ~100 B: 50 MB/s, ~4.3 TB/day if every op were retained raw (compacted by snapshots; keep the log 30 days for history, ~130 TB, approximate). Session servers: a WebSocket costs on the order of 10-50 KB of memory, so 100k connections per node is ~1-5 GB (approximate); ~20 nodes with headroom. Documents average 50 KB, so 100k hot docs per node is 5 GB of text state.

```
WS  /v1/docs/{id}/sync   client -> {client_id, client_seq, base_rev, ops:[...]}
                         server -> {ack: {client_seq, rev}} | {rev, ops:[...], from: client_id}
GET /v1/docs/{id}?rev=N  -> snapshot at revision N      GET /v1/docs/{id}/history
```

### 7.2 Data model

```mermaid
erDiagram
    DOCUMENT ||--o{ DOC_OP : appends
    DOCUMENT ||--o{ SNAPSHOT : checkpoints
    DOCUMENT ||--o{ ACL_ENTRY : guarded_by
    DOCUMENT {
        uuid doc_id PK
        bigint head_rev
        uuid session_owner "lease holder"
        bigint owner_epoch
    }
    DOC_OP {
        uuid doc_id PK
        bigint rev PK
        uuid client_id
        bigint client_seq "unique with client_id: dedupe"
        bytea op
        timestamptz ts
    }
    SNAPSHOT {
        uuid doc_id PK
        bigint rev PK
        bytea state
    }
    ACL_ENTRY {
        uuid doc_id PK
        bigint principal_id PK
        text role
    }
```

The append `INSERT INTO doc_op(doc_id, rev, ...) VALUES ($d, $head+1, ...)` with primary key `(doc_id, rev)` is the **compare-and-set on revision**: if two session servers ever both believe they own the document, only one append at each revision succeeds, so history can never fork.

### 7.3 Architecture

```mermaid
flowchart LR
    C1[Client A] <-->|websocket| S[Session server: owns doc by consistent hash + lease]
    C2[Client B] <--> S
    S -->|append rev N+1, CAS| LOG[(Op log)]
    S -->|every 500 ops or 5 min| SN[(Snapshots)]
    S --> PR[Presence: ephemeral, no log]
    GW[Gateway] -->|route by doc_id| S
    LOG --> H[History and search indexers]
```

One session server per document is a deliberate *serialization point*: it assigns the total order. Throughput per document is bounded by one core (tens of thousands of ops/s, far above human typing); scale comes from many documents.

### 7.4 Deep dives

**Operational transformation (server-ordered).** The server keeps the op log. A client may have **one operation in flight** and buffers the rest (the Jupiter model, Nichols et al. 1995, and the approach of ShareJS and of Google Docs' server-centric design). When the server receives op `o` with `base_rev = b` and its head is at `h > b`, it transforms `o` against ops `b+1..h` in order, appends it at `h+1`, acks the sender (who then transforms its buffer against the ops it missed) and broadcasts the transformed op. Cost O(h-b) transforms. This design needs only transformation property **TP1** (`apply(apply(s,a), T(b,a)) == apply(apply(s,b), T(a,b))`) because the server imposes one order. Peer-to-peer OT also needs **TP2** (transform results independent of the order in which a third op is processed), and many published transformation functions were later shown to violate TP2, which is why systems avoid P2P OT. The Rust code in section 12.3 transforms single-character inserts and deletes, breaks insert-insert ties by site id, turns a double delete into a no-op, and exhaustively tests TP1 on small cases. Counter-example it guards against: without the tie rule, two sites inserting at position 1 produce `xy` at one replica and `yx` at the other.

**CRDT sequences.** Give every character a unique identity and define order from identities, so operations commute without transformation. In **RGA** each insert names the element it follows (`origin`) and carries a Lamport-timestamp id; siblings with the same origin are ordered by descending id; delete marks a **tombstone** (the element stays so that later inserts anchored to it still resolve). The Rust sketch applies concurrent inserts in both orders and converges. Variants: Logoot/LSEQ allocate dense fractional positions (no tombstones, but position identifiers grow); YATA (Yjs) and Automerge's text type are RGA-family designs with run-length compaction (one item represents a run of consecutive characters typed by one client), which is why they are practical: naive per-character metadata is ~20-40 B per character (id plus origin), i.e. 20-40x the text size, while run-length merging brings typical documents near 1.5-3x (approximate, depends on editing pattern). Known anomaly: some sequence CRDTs **interleave** concurrent multi-character inserts at the same position (characters of two users' words alternate); RGA-style algorithms avoid it for forward typing but not every case (Kleppmann et al., "Interleaving anomalies in collaborative text editors", 2019).

| | OT (server-ordered) | CRDT (RGA/YATA) |
|---|---|---|
| Needs a central sequencer | Yes (simple correctness) | No (peer-to-peer, offline friendly) |
| Per-op work | Transform against concurrent ops; O(k) | Locate by id; O(log n) with an index, O(n) naive |
| Memory | Plain text plus op log | Metadata per item, tombstones until GC |
| Offline for days | Long rebase, costly and awkward | Natural: merge states |
| Server-side validation, permissions, search | Easy: server sees plain ops in order | Harder: the server sees ids and tombstones; still possible |
| History and undo | Op log is the history; inverse ops need transform | History is the item set; undo is semantic work in both |
| Tombstone GC | Not applicable | Needs causal stability (all replicas have seen the delete) |
| Maturity for rich text | Years of production use | Mature libraries exist; rich-text semantics still hard |

Choose server-ordered OT when you own a central server, want simple permissions and moderate offline; choose a CRDT for local-first, long offline, P2P or end-to-end encryption.

**Reconnect and duplicates.** Each op carries `(client_id, client_seq)`; the server dedupes on it, so a client that lost the ack resends safely. On reconnect the client sends its last known `rev`, the server replays `rev+1..head`, and the in-flight op is resent. **Cursors** are positions, so they are transformed through the same function as operations (a remote insert before my cursor shifts it).

### 7.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Session server crash | Clients disconnected | Heartbeat, lease expiry | Reconnect to the new owner, resume from last rev, replay from log and snapshot |
| Two servers own one doc (split brain) | Divergent histories | CAS conflicts on `(doc_id, rev)` | The log CAS rejects the loser; lease epoch fencing |
| Lost ack, client resends | Duplicate insert | Duplicate `(client, seq)` hits | Dedupe on key |
| Transformation bug | Replicas silently diverge | Periodic checksum of each client's text vs server | Fuzz testing in CI; checksum exchange every N ops, resync from snapshot on mismatch |
| Huge paste (5 MB) | Latency spike for all editors | Op size histogram | Cap op size, chunk, process out of band |
| Hot doc, 10k read-only viewers | Fan-out CPU | Per-doc subscribers | Separate broadcast tier for viewers; editors limited to ~100-200 |
| Tombstone and log growth | Memory and load time | Item count vs visible chars | Snapshot compaction; CRDT GC at causal stability |

### 7.6 Decisions and capacity

Choose server-ordered OT with a single-owner session and an op log with CAS appends: correctness is argued by TP1 and the total order, plus fuzz testing. Rejected: last-writer-wins on whole documents (loses edits); locking regions (breaks concurrency); a pure CRDT for the first version (possible, but permissions and server-side features are costlier). Capacity: 20 session nodes at ~50k ops/s each; log storage ~130 TB per 30 days at the unbatched upper bound; snapshots every 500 ops bound recovery replay to ~500 ops (~ms). Next bottleneck: connection count per node, then the log's write rate.

### 7.7 Variations

1. **Offline-first mobile (days offline).** A rebase of hundreds of ops against thousands of server ops is O(k x m) transforms; switch to a CRDT, or limit offline OT and fall back to three-way merge with conflict markers.
2. **A 10k-editor shared sheet or whiteboard.** Partition the document into independent regions (rows, blocks) each with its own sequencer, so ops on different regions never serialize; cross-region operations (move, delete a row) need a coordinator or a tree-structured CRDT.
3. **End-to-end encryption.** The server cannot read or transform plaintext, so server-side OT is impossible; use a CRDT with encrypted op payloads where the server only orders and stores opaque blobs; lose server-side search, validation and thumbnails.

### 7.8 Lab spec (lab 15b.6: convergence fuzzing and the hot-document ceiling)

Seed 1510 and 1,000 seeds derived from it. Build a server (any language) that orders ops per document and a randomized client simulator: N clients (3-8) each perform random inserts/deletes at random positions, with random delivery delays and reorderings between each client and the server, some dropped acks (resend with the same `client_seq`), some reconnects. After quiescence, every client writes its final text to `out/client_K.txt`; assert all files are identical to the server's text (`sort -u out/*.txt | wc -l` is 1, and `sdm util checksum` on the concatenation per client matches). For load, expose `POST /v1/docs/{id}/ops` and run `sdm load http --method POST --body-file op.json --path-file paths.txt --rps 20000 --duration 60s` against (a) 200 docs uniformly and (b) one hot doc. For network faults put `sdm proxy` with `drop_rate` between clients and server.
Expected: 0 divergences over 1,000 fuzz seeds; the hot-document throughput ceiling is one core of transform work (thousands to tens of thousands of ops/s; approximate) while the 200-doc case scales across cores.
Break it: remove the insert tie-break rule and watch the fuzzer find a divergence within a few seeds, then print the minimal failing case; deliver every op twice and confirm dedupe makes it a no-op; replay the log from a snapshot and verify the state checksum equals the live one.

### 7.9 Build spec (scaled down) and rubric

Acceptance: 1,000 fuzz runs of 5 clients x 200 ops converge; resend of an acked op changes nothing; server apply p99 under 5 ms with 8 editors on one document; a single hot document sustains at least 5k ops/s; snapshot plus replay equals the live state (checksum); killing the server mid-run and restarting loses no acknowledged op (every acked `(client, seq)` present).

**Rubric focus:** TP1 vs TP2 and why a central order needs only TP1; the tie-break counter-example; CAS on revision as the split-brain guard; tombstones and metadata overhead numbers; the OT/CRDT table with a recommendation.

---

## 8. Design 7: Metrics and monitoring system (time-series ingest at 10M points/s)

### 8.1 Requirements, estimation, API

Functional: ingest samples `(series, timestamp, value)`; query ranges with label matchers and aggregations; downsample for long retention; evaluate alert rules; dashboards. Non-functional: **10M samples/s** (assume 100M active series at 10 s interval); ingest availability 99.99% (never block the thing being monitored: agents buffer); query p99 under 1 s for typical dashboards (1 h range, 1k series), under 10 s for 30 days of downsampled data; data visible within 15 s; retention 15 days raw, 13 months downsampled; alerts evaluate on a path independent of heavy queries.

Estimation. Raw: 16 B/sample (8 B timestamp, 8 B float) x 10M/s = 160 MB/s = 13.8 TB/day. With Gorilla-style compression (Pelkonen et al., VLDB 2015: delta-of-delta timestamps and XOR floats; reported ~1.37 B/sample average) ~1.5 B/sample: 15 MB/s = 1.3 TB/day, 19 TB for 15 days, x3 replication = 58 TB. Downsampled to 5 min (30x fewer points) with four aggregates (min, max, sum, count) is 4/30 = 13% of raw sample count, ~13 months in ~7 TB (approximate). Memory: the in-memory head holds ~2 h per series: 720 samples x 1.5 B = ~1 KB plus index and labels ~1-2 KB (rule of thumb of ~3 KB per active series in Prometheus-style heads; approximate), so 100M series is ~300 GB, 900 GB with 3x replication. Ingest nodes: at ~250k samples/s per node (approximate; measure), 10M/s needs 40 shards x RF 3 = 120 ingesters.

```
POST /api/v1/write   (snappy-compressed protobuf: series labels + samples; the Prometheus remote-write shape)
GET  /api/v1/query_range?query=sum by (service)(rate(http_requests_total{env="prod"}[5m]))&start=&end=&step=15s
```

### 8.2 Data model

```mermaid
erDiagram
    SERIES ||--o{ CHUNK : stored_in
    SERIES ||--o{ POSTING : indexed_by
    BLOCK ||--o{ CHUNK : holds
    TENANT ||--o{ SERIES : owns
    SERIES {
        bigint series_id PK "hash of sorted labels"
        text metric_name
        text label_set "k=v pairs, sorted"
        bigint tenant_id FK
    }
    POSTING {
        text label_name PK
        text label_value PK
        bigint series_id PK
    }
    CHUNK {
        bigint series_id PK
        bigint min_ts PK
        bigint max_ts
        blob xor_encoded_samples
    }
    BLOCK {
        text block_ulid PK
        bigint min_ts
        bigint max_ts
        int resolution_ms "raw or 5m or 1h"
    }
```

A series is the unit: unique metric name plus label set. The inverted index maps each `label=value` to a sorted list of series ids (posting list); a selector `{env="prod", service=~"api.*"}` intersects lists. Cardinality of a metric is the *product* of its label cardinalities: `http_requests_total` with 50 services x 200 endpoints x 5 status codes x 1,000 pods = 50M series from one metric.

### 8.3 Architecture

```mermaid
flowchart LR
    A[Agents / scrapers] --> D[Distributors: validate, limit, hash series]
    D -->|ring, RF 3, quorum 2| I1[Ingester: WAL + head]
    D --> I2[Ingester]
    D --> I3[Ingester]
    I1 -->|every 2 h, flush block| OS[(Object store)]
    OS --> CP[Compactor + downsampler]
    CP --> OS
    OS --> SG[Store gateways: index cache]
    QF[Query frontend: split by day, cache] --> Q[Queriers]
    Q --> I1
    Q --> SG
    RU[Rule evaluator, dedicated] --> I1
    RU --> AM[Alertmanager]
```

This is the shape of Cortex, Thanos and Mimir-family systems: a hash ring for write distribution, a local WAL plus in-memory head for recent data, immutable 2-hour blocks in object storage, and a separate read path.

### 8.4 Deep dives

**Why the compression works.** Timestamps scraped every 10 s are nearly regular: the delta-of-delta is 0 for the vast majority of samples and encodes in 1 bit. Values of gauges and counters change slowly, so `value XOR previous` has many leading and trailing zero bits, stored as (leading zeros, length, meaningful bits). Hence 16 B becomes ~1.4 B on typical data and much worse on high-entropy values (random floats compress poorly): measure on *your* data, the ratio is data-dependent.

**Write path and durability.** A distributor hashes the series labels to a token on the ring and writes to RF=3 ingesters, acking at quorum 2. An ingester appends to a WAL (fsync per batch, not per sample) and updates the head; a crash replays the WAL. Out-of-order samples within a window are accepted up to a configured tolerance and otherwise rejected, because chunk encoding assumes increasing timestamps. Overload policy: shed *new series* before shedding samples of existing series (new series cost index memory and are usually the cardinality attack).

**Cardinality control.** Per-tenant active-series limit (e.g. 5M), per-metric limit, and a maximum label count and value length. A limit hit returns 429 for *new* series only. Series **churn** (a deployment replaces every pod name, creating all-new series) inflates the index even if active series stay flat: the cost is posting lists for every series ever seen in the block window, so keep pod-name-like labels out unless needed.

**Query path.** Selector, then intersect posting lists (sorted-list merge, O(sum of lengths), or skip-based galloping for very unequal lists), then fetch the chunks for matching series in the time range from ingesters (recent) and store gateways (older), decode, aggregate. The frontend splits a 30-day query into 30 one-day subqueries to parallelize and to cache by (query, day), since closed days never change. Alignment of `step` to the query window multiplies cache hits.

**Percentiles do not average.** The mean of per-host p99s is not the fleet p99. Use histograms with identical fixed bucket boundaries (bucket counts add across hosts; estimate the quantile by interpolation inside the bucket, error bounded by the bucket width), or mergeable sketches such as DDSketch (Masson, Rim and Lee, VLDB 2019; relative-error guarantee) or t-digest.

**Alerting that survives its own platform.** Rule evaluation reads from a dedicated, fast tier (ingesters) and never shares a queue with ad-hoc queries; alert state is evaluated with a `for:` duration to avoid flapping; a **dead-man's switch** alert that is always firing and routed to an external service detects a dead pipeline (silence is the signal). Monitor the monitor with a separate small stack.

### 8.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Cardinality explosion (bad label) | Ingester memory climbs, OOM | Active-series per tenant and growth rate | Limits at the distributor; reject new series; drop label via relabeling |
| Ingester crash | Brief write quorum shrink | Ring state | RF 3 quorum 2 tolerates one; WAL replay on restart (minutes for large heads) |
| Object store slow | Old-range queries slow | Store gateway latency | Index and chunk caches, query frontend result cache |
| Slow query hogs queriers | Dashboard timeouts | Query duration, bytes fetched | Per-query limits (series, bytes), per-tenant concurrency, shuffle sharding |
| Clock skew on agents | Samples rejected as too old/new | Rejected-sample counters by reason | Fix NTP; accept a skew window |
| Agent outage | Gaps in graphs | `up` series, staleness markers | Alert on `absent()` or `up == 0`; agents buffer locally |
| Downsampling bug | Wrong long-range numbers | Compare rollup vs raw on sampled series | Keep raw for 15 days; validation job |
| Pipeline silently dead | No alerts at all | Dead-man's switch not received | External watchdog |

### 8.6 Decisions and capacity

Pull vs push: pull (scrape) gives liveness for free (`up`) and central control of scrape rate; push suits short-lived jobs and firewalled edges; support both with a gateway. 2 h blocks balance WAL replay time, memory and object count. Capacity: 120 ingesters, ~10 GB each of head data; object-store ~20 TB hot; queriers scale with dashboards x series. Next bottleneck: the posting-list index memory (churn) and the query fan-out as tenants grow. Rejected: a general OLTP database (write amplification and per-row overhead of ~100 B instead of ~1.5 B); a log pipeline as metric store (cost per point); a single global instance (blast radius).

### 8.7 Variations

1. **High-cardinality events and traces (user_id, request_id as dimensions).** Not metrics: store in a columnar engine (ClickHouse-style) with sampling, and link from metrics to traces by exemplars. Rollups pre-aggregate away the high-cardinality label.
2. **1 s resolution for 2 years on 100k sensors.** 100k x 63M s = 6.3T samples; at 1.5 B that is ~9.5 TB raw, trivial; the cost is query time, so use tiered downsampling (1 s for 2 days, 10 s for 30 days, 1 m for a year, 1 h beyond) and choose the tier by query step.
3. **SaaS multi-tenancy.** Per-tenant limits, per-tenant shuffle-sharded subsets of ingesters and queriers (so one tenant's pathological query affects a fraction of capacity; the AWS Builders' Library article on shuffle sharding explains the probability argument), per-tenant retention and cost attribution.

### 8.8 Lab spec (lab 15b.7: ingest rate, bytes per sample, cardinality)

Seeds 1511, 1512. Stack `infra/compose/clickhouse.yml` (HTTP 8123); observe with `observability.yml`. Generate: `sdm gen metrics --hosts 10000 --metrics 100 --interval 10s --count 60m --seed 1511 --format csv --out m.csv` (1M series; `count` rows here is bounded by what you can load, start at 60M rows); create a table `ENGINE = MergeTree ORDER BY (host, metric, ts)` with columns `ts DateTime CODEC(DoubleDelta), host LowCardinality(String), metric LowCardinality(String), value Float64 CODEC(Gorilla)`, and an identical one with default codecs. Load via `curl --data-binary @m.csv 'http://localhost:8123/?query=INSERT%20INTO%20m%20FORMAT%20CSV'` in parallel batches. Measure rows/s, then `SELECT table, sum(data_compressed_bytes), sum(data_uncompressed_bytes), sum(rows) FROM system.parts GROUP BY table` for bytes per sample under each codec. Query: p99 across hosts for one metric over 1 h; time it at 1, 10, 100 concurrent queries. Anomalies: regenerate with `--anomaly "host=h3,at=2h,len=10m,kind=spike"` and write a query that finds it. Cardinality: add a `request_id`-like label (generate with `sdm gen users --count 1m` ids) and compare bytes per sample and `ORDER BY` locality.
Expected: well under 2 B/sample on the diurnal synthetic data with Delta/Gorilla-type codecs and several times that without (approximate, data-dependent); high-cardinality labels destroy compression and query time; ingest rate in the hundreds of thousands of rows/s on a laptop (hardware-dependent).
Break it: `kill -9` the ClickHouse container during insertion and compare the row count and `sdm util checksum` of a re-exported range against the source file; double-insert a batch and show duplicates (and discuss idempotent ingest).

### 8.9 Build spec (scaled down) and rubric

Acceptance: sustain 100k samples/s for 10 min into your own store; on-disk at most 2 B/sample (state the data); last-5-minute query for one series p99 under 50 ms and 1 h x 1k series p99 under 500 ms; a series-limit of 500k rejects new series with 429 while existing series keep ingesting; killing the ingester mid-load and restarting from the WAL yields a row count and checksum equal to the acknowledged writes; a dead-man's switch alert fires within 2 intervals of stopping ingest.

**Rubric focus:** the per-sample byte arithmetic and why compression works; head memory per series; cardinality as a product with limits; percentiles do not average; alerting path isolation.

---

## 9. Design 8: Distributed cache and CDN

### 9.1 Requirements, estimation, API

Two layers with the same physics. **Application cache cluster:** 2M ops/s peak, 95% reads, values ~1 KB average (1 B to 1 MB), dataset 20 TB, working set for a 95% hit ratio ~2 TB (measure; skew-dependent), p99 under 2 ms, tolerate a node loss without a database stampede. **CDN:** serve static and semi-static objects globally; 5 Tbit/s peak; origin must see under 3% of requests; purge propagates in under 10 s; a poisoned or stale object has a bounded blast radius.

Estimation. App cache: 2 TB / 64 GB per node = ~32 nodes (plus replicas/headroom, say 48); 2M ops/s / 48 = ~42k ops/s per node, comfortable for Redis single-thread (~100k simple ops/s without pipelining, approximate) and trivial for multi-threaded memcached. Database protection: at 95% hits, 100k reads/s reach the database; if one of 32 nodes dies, 1/32 of the keyspace misses: ~3% of the working set cold, hit ratio drops to ~92%, DB reads rise from 100k to ~160k/s (approximate) which is the stampede budget to plan for. CDN origin math: tiers multiply misses (edge 85% hit, regional 70%, shield 50%: origin fraction 0.15 x 0.30 x 0.50 = 2.25%).

```
GET /obj/{key}  -> 200 + Cache-Control: max-age=60, stale-while-revalidate=30, stale-if-error=3600, ETag
PURGE /obj/{key} | PURGE /tag/{surrogate-key}   -> 200 {propagated_pops}
cache API:  get(key) | set(key, v, ttl) | delete(key) | lease_get(key) -> {value | lease_token}
```

### 9.2 Data model

An ERD adds little; the data model is the *key and metadata*: `key = scheme|host|path|normalized_query|vary_dimensions`; `value = body + {status, headers, etag, stored_at, ttl, stale_ttl, tags[]}`; secondary index tag -> keys for group purge. Cache-key hygiene is a design decision: include in the key everything that changes the response (`Accept-Encoding` class, device class, language), and *nothing else* (tracking parameters fragment the cache; unkeyed inputs that influence the response enable cache poisoning, Kettle 2018).

### 9.3 Architecture

```mermaid
flowchart LR
    U[User] --> E[Edge PoP, L1 RAM + SSD]
    E -->|miss, consistent-hash by URL| R[Regional cache]
    R -->|miss| S[Origin shield: collapses requests]
    S -->|miss| O[Origin]
    APP[App servers] -->|client-side consistent hash| C1[Cache node 1]
    APP --> C2[Cache node 2]
    APP --> L1[In-process L1, 1-5 s TTL]
    C1 --> DB[(Database)]
```

### 9.4 Deep dives

**Placement and rebalancing.** Naive `hash(key) mod N` remaps `(N-1)/N` of keys when N changes: adding a node to 32 flushes ~97% of the cache. Consistent hashing with V virtual nodes per server moves only ~1/(N+1) of the keys when one node is added; load imbalance (max/mean) falls roughly as 1/sqrt(V) so V of 100-200 gives about 10% (approximate; measure with `sdm sim shard --scheme consistent --vnodes`). Rendezvous hashing needs no ring state at O(N) per lookup; jump consistent hash needs no memory but only supports growing or shrinking at the tail. Replicas for availability go to the next distinct nodes along the ring.

**Hot keys.** A key with 400k reads/s exceeds one node (~100k). Detect with a sampled heavy-hitter sketch (Space-Saving, Metwally et al. 2005) at the client or proxy; respond with (a) a short-TTL in-process L1 (1-5 s: the node sees at most one fetch per client per TTL), (b) replicating the key to R nodes (`key#0..R-1`, client picks randomly, writes fan out to all), (c) at the CDN, collapsing at the shield. The price is bounded staleness (the L1 TTL) and write amplification (R).

**Thundering herd and stale races.** *Mass expiry:* add random jitter (+/-10-20%) to TTLs. *Single hot key expiry:* single-flight: one request refreshes while others wait or serve stale (`stale-while-revalidate`, RFC 5861). *Delete-on-write race:* reader misses, reads the old row from the DB; writer updates the DB and deletes the key; reader then sets the old value; the cache is stale until TTL with no error anywhere. Facebook's memcache paper (Nishtala et al., NSDI 2013) fixes it with **leases**: a miss returns a token; a `delete` invalidates outstanding tokens; a `set` carrying an invalid token is rejected. The same paper uses a "gutter" pool to absorb load when a node fails instead of sending it all to the database.

**Admission and eviction.** LRU is a good default for recency; **LFU-style admission** (TinyLFU, Einziger, Friedman and Manes 2017, used in the Caffeine library as W-TinyLFU) refuses to evict a popular item for a one-time item. This matters at CDNs where in some published traces roughly three quarters of objects were requested once (approximate; trace-dependent): a "cache on second hit" Bloom filter in front keeps one-hit wonders out of expensive storage. Compare policies on *your* trace: `sdm sim cache --policy lru|lfu|2q|arc`. Size-awareness: one 2 MB video slice evicts 2,000 1 KB items; use size-aware admission or separate pools.

**Invalidation strategies.** TTL only (simple, bounded staleness); explicit purge (fast, but a distributed operation that must reach every PoP and can fail partially); **versioned immutable URLs** (`/app.3f9c2.js` with `Cache-Control: max-age=31536000, immutable`, RFC 8246) never need purging: the HTML that references them changes. Use short TTL plus revalidation (`ETag`, `If-None-Match` returns 304) for mutable resources, and `stale-if-error` so an origin outage degrades into serving stale content.

**Request routing.** Anycast (same IP announced from many PoPs; BGP picks nearest in network terms) vs DNS-based geo steering (TTL-dependent; some resolvers ignore low TTLs, so failover takes longer than the TTL says; approximate). Within a region, hashing the URL to a shield or regional node means each object has one home, which turns N edge misses into one origin fetch.

### 9.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Cache node dies | Hit ratio dips 1/N, DB load up | Hit ratio, DB QPS | Replicas, gutter pool, admission control on DB, warm replacement |
| Mass expiry / cold start | DB spike | Miss rate step | TTL jitter, gradual traffic shift, pre-warm by replaying hot keys |
| Hot key | One node saturated | Per-key sampled rates, node CPU skew | L1, replication, key splitting |
| Stale value after write | Users see old data beyond TTL | Reconciliation sampling (compare cache vs DB) | Leases, versioned keys, delete with retry queue |
| Poisoned cache entry | Wrong content for all users | Content checksum sampling, user reports | Strict cache keys, purge by tag, `Vary` normalization |
| Purge not propagated | Old content in some PoPs | Per-PoP purge ack, synthetic probes | Retry with backoff, version URLs, TTL cap as backstop |
| Origin outage | Errors on misses | Origin error rate | `stale-if-error`, negative caching of errors for a few seconds, origin shield capacity |
| Network partition cache-DB | Stale or failed reads | Timeouts | Serve stale within a bound; fail closed for correctness-critical keys |

### 9.6 Decisions and capacity

Look-aside caching with client-side consistent hashing for the app tier (no proxy hop, 1 RTT), with L1 for hot keys; read-through only at the CDN, where the cache fetches on miss. Rejected: write-through for everything (write latency and amplification for rarely read data); strong consistency through the cache (it is an accelerator, not a source of truth); one global cache (RTT and blast radius). Capacity plan: 48 nodes at ~60% memory, headroom to lose 2; re-evaluate when hit ratio falls under 93% or any node exceeds 70% CPU.

### 9.7 Variations

1. **Read-your-writes required.** After a write, route that user's reads to the primary for N seconds or carry a version token and bypass the cache if its version is older; for money or inventory do not cache.
2. **Objects span 1 KB to 2 GB.** Slice large objects (1-2 MB, byte-range keyed), separate small-object RAM pool from large-object SSD pool, and make admission size-aware.
3. **Multi-tenant isolation.** Per-tenant memory quotas with eviction inside a tenant's partition, per-tenant request rate caps, and key prefixes so a tenant's flood cannot evict others.

### 9.8 Lab spec (lab 15b.8: hit-ratio curves, remap fraction, stampede)

Seeds 1513, 1514. Offline: `sdm gen keys --keyspace 5m --dist zipf:0.99 --read-ratio 0.95 --count 20m --seed 1513 --out k.csv`; `sdm sim cache --policy lru --capacity 50000 --trace k.csv --sweep "10000,50000,250000,1000000"` for LRU, LFU, 2Q and ARC; plot hit ratio vs capacity. `sdm sim shard --nodes 32 --scheme mod --keys 5m --add-node` vs `--scheme consistent --vnodes 128` vs `rendezvous` vs `jump`: record moved fraction and max/mean. Live: build a read-through cache service in front of `sdm backend --port 8200` (set `latency_ms` const 50 via `POST /__admin/config`), with Redis (`redis.yml`) as the store; load with `sdm load http --trace` or `--path-file` from the Zipf keys at 20k rps. Stampede: expire one hot key under 5k rps for that key and read `GET /__admin/stats` (`in_flight`, `served`) with and without single-flight.
Expected: moved fraction ~97% for mod-N vs ~1/33 = 3% for consistent hashing; ARC/2Q at or above LRU on skewed traces with scans; without single-flight the origin sees concurrency on the order of (key rate x 50 ms) = ~250 concurrent fetches, with it, 1.
Break it: `docker stop` one node of `redis-cluster.yml` under load and watch DB (origin) QPS and hit ratio; reproduce the stale-set race deterministically using `sdm proxy` latency on the DB path, then fix with a lease or version check.

### 9.9 Build spec (scaled down) and rubric

Acceptance: 20k rps Zipf(0.99) over 1M keys: hit ratio at least 90% with capacity at 5% of keys (measure and report); stampede: 1,000 simultaneous requests for one missing key cause exactly 1 origin fetch per cache node; remove one of 8 nodes: moved fraction within 20% of 1/8 and origin QPS peak under 2x steady state with the gutter/admission control on; the stale-set race test passes (cache never holds a value older than the DB after the delete-write sequence completes, outside a lease window); versioned-URL objects never need purge.

**Rubric focus:** `(N-1)/N` remap arithmetic vs `1/(N+1)`; tier miss-product; hot-key detect-and-respond; the delete/set race and leases; keying hygiene and poisoning.

---
## 10. Design 9: Ticket booking and flash sale (inventory contention)

### 10.1 Requirements, estimation, API

Functional: browse an event and seat map, hold seats for a limited time, pay, receive tickets; flash-sale mode for a single hot item with fixed stock. Non-functional: an on-sale for 50k seats with 2M users waiting; **zero oversell** (never confirm more tickets than exist); fairness (no bot advantage beyond limits); seat-map read p99 under 200 ms; reservation p99 under 300 ms for admitted users and sold-out answers under 50 ms; a hold lasts 10 min and expired holds return to inventory within 10 s; availability matters less than correctness during the spike (a queue is acceptable, an oversell is not).

Estimation: 2M users in the first 60 s refreshing ~5x = 10M requests/60 s = 167k req/s average, ~300k/s peak; successful reservations at most 50k (50k seats / ~30 s drain = 1.7k/s). So **more than 95% of traffic must be answered without touching the database**. Contention ceiling: a row lock held for time `t_h` serializes updates to that row, so max throughput on one row is `1/t_h`. An interactive transaction (`SELECT ... FOR UPDATE`, application logic, `UPDATE`, `COMMIT`, ~3 network round trips of ~0.5-1 ms) holds the lock ~2-5 ms: **200-500 tx/s per row**. A single atomic statement (`UPDATE inventory SET available = available - 1 WHERE id=$1 AND available >= 1`) holds it ~0.1-0.3 ms plus commit: **~3-10k tx/s per row** (approximate; measure with the lab).

```
GET  /v1/events/{id}/seatmap                    -> snapshot (may be 1-2 s stale) , ETag
POST /v1/events/{id}/queue                      -> {queue_token, position_estimate}
POST /v1/holds     Idempotency-Key, X-Queue-Token {event_id, seat_ids[] | {section, qty}} -> 201 {hold_id, expires_at} | 409 taken | 410 sold out
POST /v1/holds/{id}/confirm  Idempotency-Key {payment_ref}                      -> 200 {order_id} | 410 hold expired
```

### 10.2 Data model

```mermaid
erDiagram
    EVENT ||--o{ SECTION : has
    SECTION ||--o{ SEAT : contains
    SEAT ||--o| HOLD : held_by
    ORDER ||--|{ ORDER_ITEM : contains
    SEAT ||--o| ORDER_ITEM : sold_as
    USER ||--o{ ORDER : places
    EVENT {
        bigint event_id PK
        timestamptz on_sale_at
        int per_user_limit
    }
    SEAT {
        bigint seat_id PK
        bigint event_id FK
        int section_id FK
        text status "available held sold"
        bigint hold_id FK
        timestamptz hold_expires_at
        int version
    }
    HOLD {
        uuid hold_id PK
        bigint user_id FK
        text idempotency_key "unique with user_id"
        text state "held confirmed released expired"
        timestamptz expires_at
    }
    ORDER {
        uuid order_id PK
        bigint user_id FK
        text payment_ref
        timestamptz created_at
    }
    ORDER_ITEM {
        uuid order_id PK
        bigint seat_id PK
    }
```

`UNIQUE(seat_id)` on `ORDER_ITEM` is the last line of defense: even if every other mechanism fails, the database cannot sell a seat twice. For general admission, replace `SEAT` rows by `INVENTORY_BUCKET(event_id, bucket_no, available)`.

### 10.3 Architecture

```mermaid
flowchart LR
    U[Users, 2M] --> CDN[CDN: static + cached seat map]
    CDN --> WR[Waiting room: admit N sessions/s, signed tokens]
    WR --> RS[Reservation service]
    RS -->|atomic conditional claim| INV[(Inventory DB, sharded by event + section)]
    RS --> SO[Sold-out flag in memory per section]
    RS --> PAY[Payment: authorize, then confirm seat, then capture]
    REAP[Hold reaper] --> INV
    INV --> OB[Outbox] --> N[Notifications, tickets]
```

### 10.4 Deep dives

**Concurrency control options for the claim.**

| Strategy | Mechanism | Throughput on one hot item | Oversell safety | Notes |
|---|---|---|---|---|
| Pessimistic interactive | `BEGIN; SELECT ... FOR UPDATE; check; UPDATE; COMMIT` | ~200-500/s (1/hold time, approximate) | Safe | Lock queue builds; p99 explodes, connection pool exhausts |
| Atomic conditional update | `UPDATE ... SET available=available-1 WHERE available>=1` returns rowcount | ~3-10k/s | Safe (the predicate is evaluated under the row lock) | Default for counters |
| Optimistic version check | `UPDATE ... WHERE version=$v` retry on 0 rows | Collapses under high contention: most attempts lose and retry | Safe | Good at low contention only |
| Bucketed counters | Split stock into B buckets, pick a random one, probe others when empty | ~B x single-row rate | Safe per bucket; global sold-out needs a scan or a coarse flag | Spreads one hot row into B rows |
| Per-seat rows with `SKIP LOCKED` | `SELECT seat FROM seat WHERE section=$s AND status='available' LIMIT 1 FOR UPDATE SKIP LOCKED` | Contention-free across different seats | Safe | "Any seat in section" semantics; named seats conflict only on the same seat |
| Redis `DECR`/Lua gate | Atomic in-memory counter or script | 100k+/s per shard | **Unsafe alone**: async replication can lose an acknowledged decrement on failover | Use as a *filter*, DB is authority |

The standard stack: a **Redis or in-process gate** admitting at most ~1.2x stock into the database (cheap rejection), a **waiting room** to cap arrival rate to what the database sustains, and a **conditional update or SKIP LOCKED** as the authority. Oversell is prevented by the database predicate plus `UNIQUE(seat_id)`, not by the gate; the gate only protects the database from load.

**The waiting room.** Admission rate = measured database capacity (e.g. 1,500 reservations/s with headroom), converted to admitted sessions/s using the conversion rate (not every admitted user reserves). Users receive a signed, time-limited token with a position; admission order is either FIFO or a randomized order within the first arrival window (a lottery for the first 5 min removes the advantage of milliseconds-faster bots and clients; FIFO is easier to explain). The queue itself is served from a CDN or a separate cheap tier; polling uses jittered intervals (server-supplied `retry_after`).

**Hold, pay, confirm ordering.** Holds have a TTL. Payment may complete after the hold expired: a seat may already belong to someone else. Safe order: (1) authorize payment (no money moves), (2) confirm: `UPDATE hold SET state='confirmed' WHERE hold_id=$h AND state='held' AND expires_at > now()` and insert the order items (unique seat), (3) capture only if step 2 succeeded, else void the authorization. Capture-first would require a refund when step 2 fails. The reaper (`UPDATE seat SET status='available' WHERE status='held' AND hold_expires_at < now()`) is for *liveness* only: confirm checks the deadline itself, so a delayed reaper never causes an incorrect confirm. The Rust state machine in section 12.4 encodes exactly that property.

**Seat map reads.** Serve a snapshot generated every 1-2 s, cached at the CDN. Staleness produces clicks on seats that were just taken: respond 409 and let the client refresh a small delta. Never read the seat map from the authoritative table at 300k req/s.

**Fairness and abuse.** Per-account and per-payment-instrument limits (e.g. 4 tickets), rate limits per IP and device, proof-of-work or challenges at queue entry (not at purchase), verified-fan pre-registration to bound the population. Idempotency keys prevent double submits from taking two seats.

### 10.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Hot row lock queue | p99 up, pool exhausted, timeouts | `pg_stat_activity` wait_event `Lock`, lock-wait time | Atomic statement, buckets, waiting room |
| App crash holding a hold | Seats stuck | Held-seat age | TTL and reaper |
| Redis failover loses decrements | Gate admits slightly too many | Gate count vs DB sold | DB is authority; gate sized with margin |
| Late payment after hold expiry | Paid but seat gone | Confirm 410 rate | Authorize-confirm-capture order; auto void |
| Double submit / retry | Two holds | Idempotency conflict counter | Unique `(user_id, idempotency_key)` |
| Seat-map stampede | CDN miss storm | Origin QPS | Snapshot cache, request collapsing |
| Waiting room failure | Everyone hits reservation | Reservation QPS vs cap | Reservation service rejects tokens it did not mint; load-shedding at 429 |
| Inventory DB failover mid-sale | Few seconds failing | Error rate | Synchronous replica so no acked claim is lost; clients retry with idempotency |

### 10.6 Decisions and capacity

Shard inventory by `(event_id, section_id)`: a claim touches one shard; the map is sharded the same way. A single Postgres primary with atomic statements sustains several thousand claims/s, so one shard per ~10 sections is plenty for 50k seats; the waiting room, not the database, absorbs the 300k/s. Rejected: a distributed lock per seat (extra system, same safety as a row lock); optimistic retry loops under a flash sale (retry storms); trusting Redis as the source of truth. At 10x (20M waiting): a front queue in multiple regions with a single home region for the event's inventory, and per-event capacity planning ahead of time (pre-scale, pre-warm; flash sales are scheduled).

### 10.7 Variations

1. **Groups of adjacent seats (qty 4 together).** A combinatorial search: maintain per-row free-run intervals, claim all seats in one transaction within one shard, retry with the next candidate run on conflict; avoid fragmenting inventory (best-fit placement).
2. **Dynamic pricing.** Price becomes part of the hold (a quote id with a validity window, as in ride hailing); price moves with sell-through, so the hold must lock the price it was shown or the UX produces disputes.
3. **20M users across regions.** One authoritative region per event (inventory is a single-owner problem; see design 10), a regionally distributed queue that admits into that region at its capacity rate; cross-region latency only affects the admitted fraction.

### 10.8 Lab spec (lab 15b.9: flash-sale contention)

Seeds 1515, 1516. Stack `postgres.yml`, optionally `redis.yml`. Build `POST /v1/reserve?item=1&user=U` four ways over the same table `inventory(item_id, available)` with `available = 10000`: (A) interactive `SELECT FOR UPDATE`, (B) atomic conditional update, (C) 16 buckets, (D) waiting room (token bucket at 2,000 admits/s) in front of B. Shape the traffic: `sdm gen trace --kind catalog --rate-per-sec 2000 --duration 60s --seed 1515 --out base.trace` for the background mix, and the spike via `sdm load http --method POST --path-file users.txt --rps-profile "0s:100,5s:20000,35s:20000,40s:200" --duration 45s --warmup 3s --concurrency 2000 --report json` where `users.txt` lines are `/v1/reserve?item=1&user=N` (generated with `seq` and `shuf`, 200k distinct users, seed documented as 1516). Measure per variant: reservations/s, p50/p99 for 2xx and for sold-out responses, `dropped_client`, DB lock waits (`SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock'` sampled each second), and **oversold = (successful reservations) - (initial stock)**, which must be 0, and `SELECT available FROM inventory` must equal `10000 - successes`.
Expected: A saturates in the hundreds of tx/s with a long tail and timeouts; B sustains several thousand/s and sells out in seconds; C scales further until sold-out detection costs; D has the lowest DB load and best p99 for admitted users at the price of queueing delay. All four: oversold = 0.
Break it: (1) `kill -9` the app mid-transaction under load and verify stock is exact after restart; (2) a Redis-gated variant with `redis.yml` Sentinel: `docker stop` the primary immediately after acks and measure gate drift versus DB truth (the DB predicate still prevents oversell); (3) remove the `available >= 1` predicate and watch `available` go negative within seconds.

### 10.9 Build spec (scaled down) and rubric

Acceptance: 10,000 units, 200k attempts in a 30 s burst (~6.7k/s peak, with the same user id repeated up to 5 times): exactly 10,000 reservations, 0 oversold, 0 users with more than the per-user limit, admitted-request p99 under 200 ms, sold-out responses p99 under 20 ms after the flag flips, each distinct idempotency key takes at most one unit; holds expire and are reusable within 5 s of TTL; with the app killed mid-burst 3 times, final `sold + held + available = total` and no negative values.

**Rubric focus:** the `1/hold-time` per-row ceiling and why the statement shape matters; DB predicate as the safety, gate and queue as load control; authorize-confirm-capture ordering; reaper for liveness only; seat-map staleness handled by 409; fairness.

---

## 11. Design 10: Multi-region active-active (replication, conflicts, failover), a design exercise

This section is an exercise with a worked solution, not a product. The scenario: a global e-commerce platform in three regions (us-east, eu-west, ap-northeast) serving profiles, carts, orders, inventory and sessions. Goal: survive loss of any region with a recovery time of minutes, serve reads locally, accept writes in the nearest region where safe.

### 11.1 Requirements, estimation

Non-functional: RTO under 5 min for a region loss; RPO: seconds for profiles and carts (async), **zero acknowledged loss for orders and payments** (or an explicit, reconciled exception); local read p99 under 50 ms; write p99 under 300 ms globally; no oversell of inventory; conflicts resolved deterministically and *measured*. Approximate inter-region round trips (vary with provider and path): us-east to eu-west 70-90 ms, us-east to ap-northeast 150-180 ms, eu-west to ap-northeast 220-250 ms. A synchronous majority commit among three regions costs one RTT to the nearest other region: ~75 ms from us-east, ~85 ms from eu-west, but ~170 ms from ap-northeast (its nearest is us-east). That is the cost of "active-active with strong consistency" and why most designs choose per-data-class strategies.

Capacity: to survive losing one of N regions, each region must run at no more than `(N-1)/N` of its provisioned capacity before the loss: 66.7% for 3 regions, 50% for 2. Total provisioned capacity is `N/(N-1) x D` = 1.5D for 3 regions versus 2D for a full active-passive standby. Also verify cloud quotas and warm caches in the survivors (see failure table).

### 11.2 Data model (replication metadata)

```mermaid
erDiagram
    REGION ||--o{ REPL_LOG : originates
    KEY_HOME ||--o{ REPL_LOG : routes
    REGION ||--o{ INV_QUOTA : holds
    REPL_LOG {
        text origin_region PK
        bigint origin_seq PK "idempotent apply"
        text entity_key
        bigint hlc "hybrid logical clock"
        text op "upsert delete merge"
        bytea payload
    }
    KEY_HOME {
        text key_prefix PK
        text home_region
        bigint epoch "fencing for failover"
    }
    INV_QUOTA {
        text sku PK
        text region PK
        int quota
        int sold
    }
```

### 11.3 Strategy per data class

| Data | Conflict profile | Strategy | Failure behavior |
|---|---|---|---|
| Profile (name, address) | Rare, one user edits | Async multi-master, per-field last-writer-wins with a **hybrid logical clock** (HLC: physical ms plus counter plus node id; Kulkarni et al. 2014) | A lost concurrent edit is acceptable; surfaced in audit |
| Shopping cart | Concurrent add/remove from two devices | Merge semantics: add-wins observed-remove set (the Dynamo cart merges by union, Dynamo paper, 2007; removal can resurrect items) | Never loses an add; may resurrect a removed item |
| Orders and payments | Must be single truth | Single writer per order: the user's **home region** owns writes; other regions read replicas or forward writes | Home loss: promote a new home by epoch fencing after a majority vote; RPO = replication lag unless synchronous replication to one other region |
| Inventory | Contended counter, must never go negative | **Escrow / bounded counter** (O'Neil 1986; Balegas et al. 2015): split stock into per-region quotas; sell locally without coordination while quota remains; rebalance asynchronously, or by a synchronous transfer request when a region runs dry | During a partition each region can sell only its own quota: lost sales, never oversell |
| Sessions, auth | Read-mostly, revocation matters | Replicated token store; revocation list replicated within seconds | Revocation latency = replication lag |
| Config and flags | Rare, central | Single leader, versioned, replicated reads | Reads stale within bound |

### 11.4 Deep dives

**Why LWW loses data, with numbers.** Two users edit the same field 150 ms apart in two regions whose clocks differ by 200 ms; with wall-clock LWW the later edit can carry the earlier timestamp and be discarded everywhere, silently. HLC keeps timestamps monotonic per node and within the clock bound of real time, and causality-respecting (a write that observed another gets a higher stamp), but **truly concurrent writes still lose one** by tie-break. The decision is data-specific: acceptable for a profile field; not acceptable for a balance (use escrow or single-writer) or a cart (use merge).

**Replication mechanics.** Per-region log of changes with `(origin_region, origin_seq)`; each region applies remote logs idempotently (skip `seq <= applied[origin]`), in per-origin order, and tags applied rows with `origin` so they are not re-shipped (**loop prevention**; without it two regions ping-pong forever). Lag is measured end to end (write timestamp to applied timestamp) and alerted at p99, not averaged. **Read-your-writes** across regions: return an HLC token with each write; a read in another region waits (bounded, ~200 ms) until its applied HLC reaches the token, else redirects to the home region.

**Failover and split brain.** Health is judged from at least two vantage points; a region that merely cannot reach *you* may be fine. For stateless tiers, steer traffic via DNS (TTL 30-60 s; some resolvers ignore low TTLs, so budget minutes) or anycast/global load balancers (faster). For single-writer data, promoting a new home while the old home is alive but partitioned creates two writers: require a **majority vote across three regions** and an epoch number carried by every write to `KEY_HOME`; a write with a stale epoch is rejected (fencing), exactly as in the scheduler. After promotion, the old home's unreplicated tail (RPO window) is **recovered on return**: exported, compared with `sdm util checksum`-style row fingerprints, and replayed through the merge function or sent for human review. Failback is as risky as failover: resync first, drain traffic gradually, switch the epoch last.

**What active-active does not protect.** A bad deploy, a poisoned event or a corrupting bug replicates to every region within seconds; logical errors need point-in-time recovery, delayed replicas (e.g. 1 h behind), and per-region staged rollouts. Active-active improves availability against infrastructure loss, not against your own software.

**Spanner-style alternative.** Synchronous Paxos replication per shard with TrueTime-bounded commit wait (Corbett et al., 2012) gives externally consistent transactions globally at the cost of a cross-region round trip per write and commit-wait on the order of the clock uncertainty (single-digit milliseconds in the paper). Compatible products place replicas by geography to keep common writes inside one continent. Choose it when you cannot tolerate application-level conflict handling and can pay the write latency.

### 11.5 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Region partition (both sides up) | Two sides accept writes | Cross-region heartbeat, replication lag climbing | Escrow limits damage; single-writer data fenced by epoch; merge on heal |
| Replication lag grows | Stale reads, bigger RPO | End-to-end lag p99 | Backpressure, prioritize order/payment streams, alert before exceeding RPO |
| Clock skew | LWW picks wrong winner | NTP offset, HLC drift vs physical | HLC; reject or flag writes with physical time too far ahead |
| Replication loop | Event storm | Origin tag hit counter | `origin` tagging, idempotent apply |
| Poison write replicates globally | Corruption everywhere | Invariant checkers per region | Delayed replica, PITR, kill switch to pause replication |
| DNS failover slow | Users hit dead region for minutes | Synthetic probes | Low TTL plus anycast; clients retry across endpoints |
| Survivor overloaded | Cascading failure | Utilization above 66% in steady state | Capacity headroom, load shedding, pre-warmed caches, tested quotas |
| Failback data loss | Missing orders after return | Reconciliation diff | Resync before cutover, checksum compare |

### 11.6 Variations

1. **Strict global uniqueness (usernames, one coupon use per user).** A uniqueness check cannot be local under partition; assign each key a home region by hash and forward the claim, accept unavailability of that key when its home is partitioned, or allocate namespaces (a prefix per region).
2. **Two regions only.** No majority exists: an automatic promotion cannot distinguish partition from failure. Add a lightweight third arbiter (witness) in a third location, or accept manual promotion with a human decision.
3. **Data residency (EU data must stay in EU).** Replication becomes partial: shard by residency, keep per-region primaries for regulated data, replicate only metadata globally; cross-border reads are forwarded, not replicated. Active-active then applies *within* a residency zone.

### 11.7 Lab spec (lab 15b.10: partition, conflicts, convergence)

Seeds 1517, 1518. Stack: `postgres-shards.yml` (use instances 5501 and 5502 as regions A and B). Load identical data: `sdm gen users --count 1m --seed 1517 --format sql --table users | psql ...` into both. Write a replicator (any language) per direction that tails changed rows (by an `updated_hlc` column), applies them to the peer with `INSERT ... ON CONFLICT (id) DO UPDATE ... WHERE excluded.updated_hlc > users.updated_hlc`, and connects **through `sdm proxy`** (`--listen :5601 --upstream localhost:5502`, and the mirror) so you can inject `latency_ms` 80, jitter, and `partition: true`. Writers: two small API services (one per region) updating random users; drive each with `sdm load http --method POST --path-file` using paths over a 10,000-user hot subset (seed 1518) so that conflicts are frequent; add an inventory table with 10,000 units split 5,000/5,000 (escrow) and a cart table as an add-wins set.
Measure: replication lag p50/p99 under 80 ms injected latency at ~2k writes/s per region; during a 30 s partition both regions keep writing; after heal, time until `sdm util checksum` of exported tables (`COPY (SELECT ... ORDER BY id) TO`) is equal in both; count of conflicting writes lost under LWW; inventory sold per region during the partition and in total; cart items lost (must be 0).
Expected: lag near the injected latency plus apply time; convergence within seconds of heal proportional to backlog; checksums equal; LWW loses the older of each conflicting pair (a count you can compute from the write logs); total sold never exceeds 10,000 and each side sells exactly up to its quota.
Break it: remove loop prevention and observe the write storm; skew region B's clock by +5 s and show LWW losing correct writes, then switch to HLC; "fail" region A (stop its API and database) under load and measure the unavailability window for clients using a health-checked client-side endpoint list and the count of writes acknowledged by A but not present in B (the RPO), reconciling them on A's return.

### 11.8 Build spec (scaled down) and rubric

Acceptance: two regions with an 80 ms injected link; replication lag p99 under 500 ms at 2k writes/s per region; after a 30 s partition with at least 60k conflicting writes the regions converge in under 10 s after heal with identical checksums and 0 divergent rows; inventory 10,000 units: total sold at most 10,000 at every instant (sample the sum of both regions each second) and each region sells its full quota during the partition; zero lost cart adds; unavailability during a simulated region loss under 60 s for clients with retry across endpoints; the report states the measured RPO in acknowledged writes lost.

**Rubric focus:** per-data-class strategy with justification; HLC vs wall-clock LWW counter-example; escrow for inventory; epoch fencing and majority vote for home promotion; `(N-1)/N` headroom arithmetic; honest statement that replicated corruption is not covered.

---

## 12. Rust examples

All four snippets are std-only, edition 2024, were compiled with `rustc --edition 2024`, and their assertions pass when run. Each is a sketch of a mechanism, not a production component.

### 12.1 Double-entry ledger invariant checker

Checks I1 (each transaction balances per currency), I3 (at least two lines), duplicate `(txn_id, line_no)` application (I4), and a no-overdraft guard (I5). The checksum is the order-independent xor-of-row-hashes idea behind `sdm util checksum` (the sdm hash function is its own; this FNV-1a version illustrates the property, order independence, not the same values).

```rust
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone)]
struct Line {
    txn_id: u64,
    line_no: u32,
    account: String,
    currency: &'static str,
    amount: i64, // minor units; debit > 0, credit < 0
}

#[derive(Debug, PartialEq)]
enum Violation {
    Unbalanced { txn_id: u64, currency: &'static str, sum: i64 },
    DuplicateLine { txn_id: u64, line_no: u32 },
    SingleSided { txn_id: u64 },
    Overdraft { account: String, balance: i64 },
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Order-independent checksum: xor of per-row hashes (same idea as `sdm util checksum`).
fn checksum(lines: &[Line]) -> u64 {
    lines
        .iter()
        .map(|l| fnv1a(format!("{}|{}|{}|{}|{}", l.txn_id, l.line_no, l.account, l.currency, l.amount).as_bytes()))
        .fold(0, |a, h| a ^ h)
}

fn check(lines: &[Line], no_overdraft: &HashSet<&str>) -> (Vec<Violation>, BTreeMap<String, i64>) {
    let mut v = Vec::new();
    let mut seen = HashSet::new();
    let mut per_txn: BTreeMap<(u64, &'static str), i64> = BTreeMap::new();
    let mut count: HashMap<u64, usize> = HashMap::new();
    let mut bal: BTreeMap<String, i64> = BTreeMap::new();
    for l in lines {
        if !seen.insert((l.txn_id, l.line_no)) {
            v.push(Violation::DuplicateLine { txn_id: l.txn_id, line_no: l.line_no });
            continue; // do not double count
        }
        *per_txn.entry((l.txn_id, l.currency)).or_default() += l.amount;
        *count.entry(l.txn_id).or_default() += 1;
        *bal.entry(l.account.clone()).or_default() += l.amount;
    }
    for ((txn_id, currency), sum) in per_txn {
        if sum != 0 {
            v.push(Violation::Unbalanced { txn_id, currency, sum });
        }
    }
    for (txn_id, n) in count {
        if n < 2 {
            v.push(Violation::SingleSided { txn_id });
        }
    }
    for (acct, b) in &bal {
        // liability accounts carry credit (negative) balances; customer wallets must stay <= 0 here
        if no_overdraft.contains(acct.as_str()) && *b > 0 {
            v.push(Violation::Overdraft { account: acct.clone(), balance: *b });
        }
    }
    (v, bal)
}

fn main() {
    let l = |t, n, a: &str, amt| Line { txn_id: t, line_no: n, account: a.into(), currency: "USD", amount: amt };
    let mut lines = vec![
        l(1, 0, "psp_clearing", 1000), l(1, 1, "wallet:alice", -1000),   // top-up
        l(2, 0, "wallet:alice", 300), l(2, 1, "wallet:bob", -300),       // transfer
    ];
    let guard: HashSet<&str> = ["wallet:alice", "wallet:bob"].into();
    let (v, bal) = check(&lines, &guard);
    assert!(v.is_empty());
    assert_eq!(bal.values().sum::<i64>(), 0); // global zero-sum
    let c0 = checksum(&lines);
    lines.reverse();
    assert_eq!(c0, checksum(&lines)); // order independent
    lines.push(l(3, 0, "wallet:bob", 50)); // forgot the other side
    lines.push(l(2, 1, "wallet:bob", -300)); // replayed line
    let (v, _) = check(&lines, &guard);
    println!("{v:?}");
    assert!(v.contains(&Violation::Unbalanced { txn_id: 3, currency: "USD", sum: 50 }));
    assert!(v.contains(&Violation::SingleSided { txn_id: 3 }));
    assert!(v.contains(&Violation::DuplicateLine { txn_id: 2, line_no: 1 }));
}
```

### 12.2 Geohash-style cell index with nearest-neighbor search

The Morton interleave is what a geohash does to latitude and longitude bits, and equal to descending a quadtree to a fixed depth. `knn` scans square rings of cells and stops when the k-th best distance is within the minimum distance any unscanned ring can contain, then the test compares against brute force on 20,000 points. Distance is equirectangular, adequate under ~100 km away from the poles.

```rust
use std::collections::HashMap;

const R_M: f64 = 6_371_000.0;

#[derive(Clone, Copy, Debug)]
struct Pt { id: u32, lat: f64, lon: f64 }

/// Interleave bits of x and y (Morton / Z-order). A geohash is exactly this on lat/lon bits.
fn morton(x: u32, y: u32) -> u64 {
    fn spread(v: u32) -> u64 {
        let mut v = v as u64;
        v = (v | (v << 16)) & 0x0000_FFFF_0000_FFFF;
        v = (v | (v << 8)) & 0x00FF_00FF_00FF_00FF;
        v = (v | (v << 4)) & 0x0F0F_0F0F_0F0F_0F0F;
        v = (v | (v << 2)) & 0x3333_3333_3333_3333;
        (v | (v << 1)) & 0x5555_5555_5555_5555
    }
    spread(x) | (spread(y) << 1)
}

/// Equirectangular distance in meters: fine below ~100 km away from the poles.
fn dist_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let x = (b.1 - a.1).to_radians() * ((a.0 + b.0) / 2.0).to_radians().cos();
    let y = (b.0 - a.0).to_radians();
    R_M * (x * x + y * y).sqrt()
}

struct Grid { level: u32, cells: HashMap<u64, Vec<Pt>> }

impl Grid {
    fn new(level: u32) -> Self { Grid { level, cells: HashMap::new() } }
    fn n(&self) -> i64 { 1i64 << self.level }
    fn cell(&self, lat: f64, lon: f64) -> (i64, i64) {
        let n = self.n() as f64;
        let x = (((lon + 180.0) / 360.0) * n).floor() as i64;
        let y = (((lat + 90.0) / 180.0) * n).floor() as i64;
        (x.rem_euclid(self.n()), y.clamp(0, self.n() - 1))
    }
    fn insert(&mut self, p: Pt) {
        let (x, y) = self.cell(p.lat, p.lon);
        self.cells.entry(morton(x as u32, y as u32)).or_default().push(p);
    }
    /// k nearest by expanding square rings of cells until the next ring cannot beat the kth best.
    fn knn(&self, lat: f64, lon: f64, k: usize) -> Vec<(f64, u32)> {
        let (cx, cy) = self.cell(lat, lon);
        let cell_h = R_M * std::f64::consts::PI / self.n() as f64;
        let cell_w = |lat: f64| R_M * 2.0 * std::f64::consts::PI / self.n() as f64 * lat.to_radians().cos();
        let mut best: Vec<(f64, u32)> = Vec::new();
        for r in 0..self.n() {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r { continue; } // ring only
                    let (x, y) = ((cx + dx).rem_euclid(self.n()), cy + dy);
                    if y < 0 || y >= self.n() { continue; }
                    if let Some(v) = self.cells.get(&morton(x as u32, y as u32)) {
                        for p in v { best.push((dist_m((lat, lon), (p.lat, p.lon)), p.id)); }
                    }
                }
            }
            best.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            best.truncate(k);
            // anything in ring r+1 or beyond is at least r full cells away
            let worst_lat = (lat.abs() + (r as f64 + 1.0) * 180.0 / self.n() as f64).min(89.0);
            let min_step = cell_h.min(cell_w(worst_lat));
            if best.len() == k && best[k - 1].0 <= r as f64 * min_step { break; }
        }
        best
    }
}

fn main() {
    let mut g = Grid::new(14); // ~2.4 km x 1.2 km cells at the equator-ish; tune to match query radius
    let mut s: u64 = 12345; // xorshift for deterministic points around Seoul-ish
    let mut next = || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s >> 11) as f64 / (1u64 << 53) as f64 };
    let mut all = Vec::new();
    for id in 0..20_000 {
        let p = Pt { id, lat: 37.4 + next() * 0.3, lon: 126.8 + next() * 0.4 };
        all.push(p);
        g.insert(p);
    }
    let q = (37.55, 127.0);
    let got = g.knn(q.0, q.1, 5);
    let mut brute: Vec<(f64, u32)> = all.iter().map(|p| (dist_m(q, (p.lat, p.lon)), p.id)).collect();
    brute.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    brute.truncate(5);
    assert_eq!(got.iter().map(|x| x.1).collect::<Vec<_>>(), brute.iter().map(|x| x.1).collect::<Vec<_>>());
    println!("nearest: {:?}", got[0]);
}
```

### 12.3 OT transform for text and an RGA sequence CRDT

`transform(a, b)` rewrites `a` to apply after `b`. The test enumerates every pair of concurrent single-character operations on a 3-character document and checks TP1. The `Rga` converges when concurrent inserts at the same origin arrive in opposite orders, and ignores duplicate delivery. It requires causal delivery (an insert's origin already present) and linear scans; real implementations index and compact runs.

```rust
// OT for single-character insert/delete, plus an RGA-style sequence CRDT.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op { Ins { pos: usize, ch: char, site: u8 }, Del { pos: usize }, Nop }

fn apply(s: &mut Vec<char>, op: Op) {
    match op {
        Op::Ins { pos, ch, .. } => s.insert(pos, ch),
        Op::Del { pos } => { s.remove(pos); }
        Op::Nop => {}
    }
}

/// Rewrite `a` so it applies after `b` (both were generated against the same state).
fn transform(a: Op, b: Op) -> Op {
    match (a, b) {
        (Op::Nop, _) => Op::Nop,
        (_, Op::Nop) => a,
        (Op::Ins { pos: p, ch, site }, Op::Ins { pos: q, site: sb, .. }) => {
            if p < q || (p == q && site < sb) { a } else { Op::Ins { pos: p + 1, ch, site } }
        }
        (Op::Ins { pos: p, ch, site }, Op::Del { pos: q }) => {
            if p <= q { a } else { Op::Ins { pos: p - 1, ch, site } }
        }
        (Op::Del { pos: p }, Op::Ins { pos: q, .. }) => {
            if p < q { a } else { Op::Del { pos: p + 1 } }
        }
        (Op::Del { pos: p }, Op::Del { pos: q }) => {
            if p < q { a } else if p == q { Op::Nop } else { Op::Del { pos: p - 1 } }
        }
    }
}

// ---- RGA ----
#[derive(Clone, Debug)]
struct Elem { id: (u32, u8), origin: Option<(u32, u8)>, ch: char, dead: bool }
#[derive(Default, Clone)]
struct Rga { v: Vec<Elem> }
#[derive(Clone, Copy, Debug)]
enum RgaOp { Ins { id: (u32, u8), origin: Option<(u32, u8)>, ch: char }, Del { id: (u32, u8) } }

impl Rga {
    fn idx(&self, id: (u32, u8)) -> usize { self.v.iter().position(|e| e.id == id).expect("causal delivery") }
    fn apply(&mut self, op: RgaOp) {
        match op {
            RgaOp::Ins { id, origin, ch } => {
                if self.v.iter().any(|e| e.id == id) { return; } // idempotent
                let mut i = origin.map_or(0, |o| self.idx(o) + 1);
                // skip siblings and their subtrees that carry a larger id: they win the slot nearer the origin
                while i < self.v.len() && self.v[i].id > id { i += 1; }
                self.v.insert(i, Elem { id, origin, ch, dead: false });
            }
            RgaOp::Del { id } => { let i = self.idx(id); self.v[i].dead = true; }
        }
    }
    fn text(&self) -> String { self.v.iter().filter(|e| !e.dead).map(|e| e.ch).collect() }
    fn visible_id(&self, pos: usize) -> Option<(u32, u8)> { self.v.iter().filter(|e| !e.dead).nth(pos).map(|e| e.id) }
}

fn main() {
    // TP1 convergence: every pair of concurrent ops on "abc"
    let base: Vec<char> = "abc".chars().collect();
    let mut ops = vec![Op::Del { pos: 0 }, Op::Del { pos: 1 }, Op::Del { pos: 2 }];
    for p in 0..=3 { ops.push(Op::Ins { pos: p, ch: 'x', site: 1 }); ops.push(Op::Ins { pos: p, ch: 'y', site: 2 }); }
    for &a in &ops { for &b in &ops {
        let (mut s1, mut s2) = (base.clone(), base.clone());
        apply(&mut s1, a); apply(&mut s1, transform(b, a));
        apply(&mut s2, b); apply(&mut s2, transform(a, b));
        // same-site same-position inserts are not concurrent in practice; skip equal ops from one site
        let same_site_tie = matches!((a, b), (Op::Ins { pos: p, site: x, .. }, Op::Ins { pos: q, site: y, .. }) if p == q && x == y);
        if !same_site_tie { assert_eq!(s1, s2, "{a:?} {b:?}"); }
    }}
    // RGA: two sites insert at the start concurrently, deliver in opposite orders
    let mut a = Rga::default(); let mut b = Rga::default();
    let h = RgaOp::Ins { id: (1, 1), origin: None, ch: 'h' };
    a.apply(h); b.apply(h);
    let o1 = RgaOp::Ins { id: (2, 1), origin: Some((1, 1)), ch: 'i' };
    let o2 = RgaOp::Ins { id: (2, 2), origin: Some((1, 1)), ch: 'o' };
    let del = RgaOp::Del { id: (1, 1) };
    for op in [o1, o2, del] { a.apply(op); }
    for op in [o2, o1, del] { b.apply(op); }
    assert_eq!(a.text(), b.text());
    println!("{} {:?}", a.text(), a.visible_id(0));
}
```

### 12.4 Inventory reservation state machine

Hold, confirm, release, expire, with idempotent retries and the property that matters: `confirm` checks the deadline itself, so correctness does not depend on the reaper running. The invariant `sold + held <= total` is asserted after every mutation.

```rust
use std::collections::HashMap;

#[derive(Debug, PartialEq, Clone, Copy)]
enum HoldState { Held { expires_at: u64 }, Confirmed, Released, Expired }

#[derive(Debug, PartialEq)]
enum Err { SoldOut, UnknownHold, Expired, BadState }

struct Hold { qty: u32, state: HoldState }

struct Inventory {
    total: u32,
    sold: u32,
    held: u32,
    holds: HashMap<String, Hold>, // key = client idempotency key
}

impl Inventory {
    fn new(total: u32) -> Self { Inventory { total, sold: 0, held: 0, holds: HashMap::new() } }
    fn invariant(&self) { assert!(self.sold + self.held <= self.total); }
    fn available(&self) -> u32 { self.total - self.sold - self.held }

    fn hold(&mut self, key: &str, qty: u32, now: u64, ttl: u64) -> Result<(), Err> {
        if self.holds.contains_key(key) { return Ok(()); } // idempotent retry
        if qty > self.available() { return Err(Err::SoldOut); }
        self.held += qty;
        self.holds.insert(key.into(), Hold { qty, state: HoldState::Held { expires_at: now + ttl } });
        self.invariant();
        Ok(())
    }
    fn confirm(&mut self, key: &str, now: u64) -> Result<(), Err> {
        let h = self.holds.get_mut(key).ok_or(Err::UnknownHold)?;
        match h.state {
            HoldState::Confirmed => Ok(()), // idempotent
            HoldState::Held { expires_at } if now < expires_at => {
                h.state = HoldState::Confirmed;
                self.held -= h.qty; self.sold += h.qty;
                self.invariant(); Ok(())
            }
            HoldState::Held { .. } | HoldState::Expired => Err(Err::Expired), // reaper may not have run yet
            HoldState::Released => Err(Err::BadState),
        }
    }
    fn release(&mut self, key: &str) -> Result<(), Err> {
        let h = self.holds.get_mut(key).ok_or(Err::UnknownHold)?;
        match h.state {
            HoldState::Held { .. } => { h.state = HoldState::Released; self.held -= h.qty; Ok(()) }
            HoldState::Released => Ok(()),
            _ => Err(Err::BadState),
        }
    }
    /// Reaper: run periodically; correctness never depends on it because confirm checks the deadline.
    fn expire(&mut self, now: u64) -> u32 {
        let mut freed = 0;
        for h in self.holds.values_mut() {
            if let HoldState::Held { expires_at } = h.state {
                if now >= expires_at { h.state = HoldState::Expired; self.held -= h.qty; freed += h.qty; }
            }
        }
        freed
    }
}

fn main() {
    let mut inv = Inventory::new(2);
    assert!(inv.hold("a", 1, 0, 600).is_ok());
    assert!(inv.hold("a", 1, 1, 600).is_ok()); // retry, no double hold
    assert!(inv.hold("b", 1, 0, 600).is_ok());
    assert_eq!(inv.hold("c", 1, 0, 600), Err(Err::SoldOut));
    assert!(inv.confirm("a", 100).is_ok());
    assert_eq!(inv.confirm("b", 700), Err(Err::Expired)); // late payment
    assert_eq!(inv.expire(700), 1);
    assert!(inv.hold("c", 1, 701, 600).is_ok()); // seat returns to the pool
    assert_eq!(inv.sold, 1);
    println!("available={} held={} sold={}", inv.available(), inv.held, inv.sold);
}
```

---

## 13. Cross-cutting patterns

| Pattern | Where it appeared | The rule |
|---|---|---|
| Idempotency key plus stored response | Payments, bookings, scheduler runs, doc ops | Key scoped to the caller; compare request hash; retention longer than the retry horizon |
| Conditional write as the arbiter | Payment state, driver CAS, seat claim, doc revision CAS, `UNIQUE(job, scheduled_for)` | Never read-then-write; put the predicate in the statement |
| Lease plus fencing token | Scheduler, doc session owner, multi-region home | A lease cannot stop a zombie; the resource must reject lower tokens |
| Outbox | Payments webhooks, order notifications | Write the event in the same transaction as the state change |
| Single-flight and request collapsing | Cache, CDN shield, seat map | One fetch per key per node |
| Split the hot thing | Sub-accounts, bucketed counters, key replicas | Split on write, merge on read |
| Admission control in front | Waiting room, series limits, rate caps | Reject cheaply before the expensive resource |
| Deterministic outputs | Transcode chunks, ledger txn ids | Retries overwrite themselves |
| Reconciliation as a control | PSP report, ledger checker, checksum compare, escrow audit | Measure divergence; do not assume zero |
| Immutable snapshot plus atomic swap | Autocomplete index, metrics blocks, CDN versioned assets | Readers never lock |

---

## 14. Day-by-day plan (8 days, 1.5-3 h each)

The companion files `labs.md` (ten labs, 15b.1-15b.10, one per design in order), `project.md` (build one design from its build spec and write the design document), `drills.md` (estimation and reasoning drills) and `review.md` (self-check questions and interview prompts) accompany this lesson.

| Day | Read | Do | Output |
|---|---|---|---|
| 1 | Section 2 (payments) | Run the ledger snippet (12.1); lab 15b.1 up to the first `kill -9`; start `drills.md` payments estimation | Invariant queries returning zero rows; checksum before/after crash |
| 2 | Section 3 (ride hailing) + 12.2 | Lab 15b.2: cell-size sweep, recall vs brute force, double-dispatch test | U-shaped latency curve; recall 1.0 |
| 3 | Sections 4 (video) and 5 (scheduler) | Labs 15b.3 (pipeline speedup, resumable upload) and 15b.4 (burst lateness, fencing) | Speedup table vs formula; fencing rejects stale writer |
| 4 | Section 6 (autocomplete, crawler) | Lab 15b.5 both halves | Memory/latency table, politeness gap histogram |
| 5 | Section 7 (collaboration) + 12.3 | Lab 15b.6: fuzzer on your own server; remove the tie-break and find the bug | 1,000 seeds converge; minimal counter-example |
| 6 | Sections 8 (metrics) and 9 (cache/CDN) | Labs 15b.7 and 15b.8 | Bytes/sample with and without codec; remap fractions; stampede curve |
| 7 | Section 10 (flash sale) + 12.4 | Lab 15b.9, all four strategies | Throughput and p99 per strategy; oversold 0 |
| 8 | Section 11 (multi-region) + 13 | Lab 15b.10; then choose one design and start `project.md`; complete `review.md` self-checks and one interview prompt timed at 45 min | Convergence time vs partition length; a design doc draft |

Lab numbering: 15b.1 payments, 15b.2 ride hailing, 15b.3 video, 15b.4 scheduler, 15b.5 autocomplete and crawler, 15b.6 collaborative editing, 15b.7 metrics, 15b.8 cache and CDN, 15b.9 flash sale, 15b.10 multi-region.

---

## 15. Anti-patterns and interview traps

1. **"Exactly-once" as a feature.** Delivery is at-least-once; exactly-once is at-least-once plus idempotent effects. Say where the key lives and how long it is retained.
2. **Treating a timeout as failure** (payments, jobs). The honest state is unknown; the design must have an UNKNOWN state and a resolver.
3. **Mutable balances on hot rows** with no plan for the 1/hold-time ceiling.
4. **Floats or independent rounding for money**; ledgers you can UPDATE; reconciliation absent.
5. **Redis as the system of record for inventory or money**; async replication loses acknowledged writes on failover.
6. **A global lock or global sequencer** where partitioning by key (merchant, event, document, host) would do.
7. **"Just use Kafka"** without stating what order, durability and consumer semantics are needed, and what happens on redelivery.
8. **Sharding the geo index for capacity** when it is 100 MB; the real constraint is the update rate and blast radius.
9. **Searching only the home cell** for nearest neighbors; recall below 1 on boundaries.
10. **Averaging percentiles**; unbounded label cardinality.
11. **Wall-clock LWW** for anything where a lost write matters; claiming active-active solves logical corruption.
12. **Failover plans never exercised**, and capacity at 90% in each region.
13. **Ignoring politeness math** in a crawler, or caching a mutable manifest like an immutable segment.
14. **Starting with boxes before the single hard problem.** In each design here name it in one sentence first: payments (unknown outcomes and invariants), ride hailing (update rate and double dispatch), video (parallel idempotent pipeline and egress), scheduler (ownership and zombies), autocomplete (immutable index swap), crawler (politeness), collaboration (convergence), metrics (cardinality and bytes/sample), cache (hot keys and the stale-set race), flash sale (the single-row ceiling), multi-region (which data tolerates which conflict).

---

## 16. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): chapters 5 (replication, conflicts), 7 (transactions), 8 (fencing tokens, clocks), 9 (consistency), 11 (stream processing, idempotence).
* Betsy Beyer et al., *Site Reliability Engineering* (Google, 2016), chapters on handling overload, cascading failures and distributed consensus; *The Site Reliability Workbook* (2018).
* Alex Petrov, *Database Internals* (2019): replication, consensus, LSM and B-tree storage underlying ledgers and time-series stores.
* Giuseppe DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store" (SOSP 2007): vector clocks, shopping cart merge, sloppy quorums.
* James C. Corbett et al., "Spanner: Google's Globally-Distributed Database" (OSDI 2012): TrueTime, externally consistent transactions.
* Tom Pelkonen et al., "Gorilla: A Fast, Scalable, In-Memory Time Series Database" (VLDB 2015).
* Rajesh Nishtala et al., "Scaling Memcache at Facebook" (NSDI 2013): leases, gutter pools, regional pools.
* Gil Einziger, Roy Friedman, Ben Manes, "TinyLFU: A Highly Efficient Cache Admission Policy" (ACM TOS 2017).
* Allan Heydon and Marc Najork, "Mercator: A Scalable, Extensible Web Crawler" (World Wide Web, 1999); Gurmeet Singh Manku, Arvind Jain, Anish Das Sarma, "Detecting Near-Duplicates for Web Crawling" (WWW 2007).
* C. A. Ellis and S. J. Gibbs, "Concurrency Control in Groupware Systems" (SIGMOD 1989); David Nichols et al., "High-Latency, Low-Bandwidth Windowing in the Jupiter Collaboration System" (UIST 1995); Hyun-Gul Roh et al., "Replicated abstract data types: Building blocks for collaborative applications" (JPDC 2011); Marc Shapiro et al., "Conflict-free Replicated Data Types" (SSS 2011); Martin Kleppmann et al., "Interleaving anomalies in collaborative text editors" (PaPoC 2019).
* Sandeep Kulkarni et al., "Logical Physical Clocks and Consistent Snapshots in Globally Distributed Databases" (2014): hybrid logical clocks.
* Patrick O'Neil, "The Escrow Transactional Method" (ACM TODS 1986).
* George Varghese and Tony Lauck, "Hashed and Hierarchical Timing Wheels" (SOSP 1987).
* Charles Masson, Jee E. Rim, Homin K. Lee, "DDSketch: A Fast and Fully-Mergeable Quantile Sketch with Relative-Error Guarantees" (VLDB 2019).
* RFC 8216 (HTTP Live Streaming), RFC 5861 (stale-while-revalidate and stale-if-error), RFC 8246 (immutable), RFC 9309 (Robots Exclusion Protocol).
* Amazon Builders' Library: "Workload isolation using shuffle-sharding" and "Making retries safe with idempotent APIs".
* Stripe API documentation on idempotent requests (design reference for the idempotency-key contract).
