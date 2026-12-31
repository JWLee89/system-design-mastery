# Module 16 project: the four capstones and the design-review checklist

This file is the project for module 16. It contains four capstone specifications (marketplace, chat and presence, event-driven analytics, resilience gauntlet) and the
design-review checklist you apply to your own work. Read `README.md` sections 2-9 first; this file states what you must build and how it is graded, and does not repeat the
lesson's mechanism discussions. Language, frameworks and stores are your choice; every requirement is observable over HTTP, SQL, files or metrics.

## 1. Common rules (all four capstones)

**Scale levels.** L0 functional on tiny data; L1 about 1/10 data and 1/10-1/5 traffic with real components and real failure injection; L2 full data volume at the largest rate your
hardware sustains; L3 target rate or L2 plus validated extrapolation. Required: L1 plus a written extrapolation for what L1 does not show (README 3.3: at least four geometrically spaced scales per
resource, a fitted model, the binding limit, an uncertainty factor of 1.5-3x, and a list of what extrapolation cannot show).

**Repository layout per capstone** (`capstone-NAME/`): `spec.md`, `design/design-doc.md` plus `design/adr/NNNN-*.md`, `design/predictions.md`, `deploy/`, `scenarios/` (one command each: `run-baseline.sh`,
`run-flash.sh` or equivalent, `run-gauntlet.sh`), `results/` (raw `sdm --out` JSON), `tests/` (acceptance tests, exit 0 or 1), `RESULTS.md` (predicted vs measured, bottleneck).

**Hold-out rule.** Commit `design/predictions.md` (numeric predictions for p99, throughput, recovery time and data-loss window per scenario) before the first run; afterwards add an "observed" column, never edit predictions.

**Shared rubric (100 points per capstone).**

| Criterion | Points | Levels (0-25% / 50% / 75% / 100% of the points) |
|---|---|---|
| Acceptance tests and invariants | 30 | few pass / happy paths pass / all pass at L1 / all pass and the invariant checkers run continuously and detect injected corruption |
| SLO evidence at stated level | 20 | anecdotes / one run with percentiles / predicted-vs-measured table and named bottleneck / plus load-latency curve with knee and an extrapolation with uncertainty |
| Design document | 20 | headings only / complete but unquantified / quantified with diagrams / plus at least 5 ADRs each with a rejected alternative and a revisit trigger |
| Failure analysis | 20 | paper only / 3 injections / 6 injections with hypothesis and mitigation / plus reruns after fixes and residual risk stated |
| Operability and cost | 10 | none / dashboards / alerts tied to SLOs and 3 runbooks / plus monthly cost model with top drivers and half-budget plan |

Bands: below 60 redo the weakest criterion; 60-79 competent; 80-89 strong; 90+ would survive a staff-level review.

**Design document headings** (from `templates/design-doc.md`; every section filled, none empty): 1 Summary, 2 Requirements, 3 Estimation, 4 API, 5 Data model, 6 Architecture, 7 Trade-offs considered,
8 Failure analysis, 9 Capacity plan, 10 Rollout, 11 Open questions, Appendix (experiments and measurements). Each capstone below adds required content to those headings.

---

## 2. Capstone 1: Marketplace at scale

### Scenario

Sellers list products; buyers browse, search, fill carts, order, pay through an external provider, and track order status. Once an hour a flash sale exposes 500 units of one product to a crowd.

### Requirements

| ID | Requirement |
|---|---|
| M-R1 | Catalog browse and product detail served from a read-optimized path; stale up to 60 s allowed |
| M-R2 | Search over title and category with the choice of engine justified by a measurement; seller updates visible in search within 60 s (p99) |
| M-R3 | Cart with read-your-writes; store and failure behavior chosen and documented |
| M-R4 | Order placement is idempotent per client key; order state machine `pending -> paid -> shipped -> delivered`, plus `cancelled` and `refunded` |
| M-R5 | Payment through a provider stub (`sdm backend`, lognormal latency, 0.5% errors); timeouts never cause double charges; unknown outcomes are reconciled |
| M-R6 | Inventory never oversells (`stock >= 0`, sold units at most stock) at any time, including the flash sale |
| M-R7 | Async effects (email, indexing, analytics) via a queue or log with an outbox; no dual writes |
| M-R8 | Order history read-your-writes for the latest order |

### Load profile

```sh
sdm gen users --count 20m --seed 42            # L1: 2m
sdm gen products --count 1m --categories 50 --seed 42     # L1: 100k
sdm gen orders --count 100m --users 20m --user-skew zipf:1.1 --seed 42      # L1: 10m
sdm gen order-items --orders 100m --products 1m --items-per-order mean:3 --product-skew zipf:1.0 --seed 42
sdm gen trace --kind catalog --rate-per-sec 5000 --duration 10m --seed 42 --out catalog.trace     # L1: --rate-per-sec 1000
sdm load http --url $LB --trace catalog.trace --rps 5000 --duration 10m --warmup 60s --report json --out results/baseline.json
```

Peak mix: browse 55%, search 20%, cart 12%, order history 7%, checkout 3% (150 rps), seller updates 3%. Flash sale: at t = 60 s, 500 units, 2,000 rps to that SKU's checkout for 30 s on top of baseline
(about 60,000 attempts, 120 per unit).

### SLOs

| SLI | SLO |
|---|---|
| Browse success and p99 | 99.95% non-5xx, p99 < 150 ms |
| Search p99 | < 400 ms at 99.9% success |
| Checkout (excluding provider declines) | 99.9%, p99 < 1.2 s |
| Search freshness after seller update | p99 < 60 s |
| Oversell | exactly 0 |
| Duplicate charge effect | exactly 0 |

### Milestones

| # | Milestone | Done when |
|---|---|---|
| 1 | Spec and estimate | `spec.md` signed off; `design/predictions.md` committed with predicted knee and flash-sale outcomes; calculator output attached |
| 2 | Core services at L0/L1 | M-R1..M-R4 work; data loaded at L1 volume; baseline run at 50% of target |
| 3 | Payments and inventory | M-R5, M-R6; AT-M1..AT-M3 pass |
| 4 | Async and search | M-R2, M-R7; AT-M6 passes |
| 5 | Baseline SLOs | AT-M4 at L1 rate with load-latency curve (7 steps) and knee marked |
| 6 | Flash sale and failures | `run-flash.sh` passes; AT-M5; three failure injections with results |
| 7 | Document and review | Design doc complete; self-review (section 6) done; score computed |

### Acceptance tests

AT-M1 no oversell (orders for the SKU at most 500, stock at least 0, sold 500 when demand exceeded stock); AT-M2 50 concurrent identical checkouts with one idempotency key produce one order and one payment; AT-M3 provider `fail_mode: hang`
for 60 s leaves no order stuck in `pending` forever (a reconciler resolves it) and no double charge; AT-M4 10 minutes at the level's rate meeting the SLOs after `--warmup 60s`; AT-M5 `kill -9` of the primary database mid-run, then
`sdm util checksum` of orders equals the client-side acknowledged export; AT-M6 update 10,000 products and report the freshness lag histogram.

### Required in the design doc

* Estimation (section 3): the 5,000 rps derivation (20M x 15% x 40 / 86,400 x 3.6), the per-node ceiling you measured, N-1 sizing for 2, 3 and 4 zones, DB sizing by write rate and working set, monthly cost at 5k rps.
* Data model (section 5): ERD with cardinalities; shard key decision (user id versus order id) with the seller-report serving path (read model or OLAP).
* Trade-offs (section 7): the five flash-sale mechanisms compared (pessimistic lock, conditional update, sharded counter, Redis gate with DB as arbiter, queue) with your measured numbers; Elasticsearch versus Postgres FTS with a measurement; cart store choice.
* Failure analysis (section 8): degradation when search is down, payment latency triples, the order DB goes read-only; Redis failover effect on carts and on the gate.

### Stretch

Second-region read path; provider webhooks with duplicates and reordering; CQRS read model for seller dashboards.

---

## 3. Capstone 2: Real-time chat and presence

### Scenario

Users hold persistent connections, join rooms (1:1, groups, large channels), exchange messages with delivery and read state, and see contacts' presence. Target 1M concurrent connections; demonstrate a slice and extrapolate.

### Requirements

| ID | Requirement |
|---|---|
| C-R1 | Persistent gateway connections (WebSocket or a TCP framing of your choice) with heartbeat every 30 s |
| C-R2 | Send, ack, deliver; per-room sequence numbers from one writer per room; clients sync by `after_seq` |
| C-R3 | At-least-once delivery with client-side dedupe by message id; no acknowledged message lost when one gateway or one storage node dies |
| C-R4 | Delivery and read receipts as per-member watermarks, not per-message rows |
| C-R5 | Presence as soft state with TTL 90 s; changes fan out only to online contacts |
| C-R6 | Offline inbox with a sync cursor; reconnect storms are survivable (client jittered exponential backoff; server-side admission) |
| C-R7 | Large rooms (up to 10,000) use a non-per-recipient write path |

### Load profile (target model and L1 slice)

Target: 1M connections; 16.7k msg/s (1 per user-minute); mean 20 online recipients per message gives 333k deliveries/s; heartbeats 33.3k/s; presence notifications about 41.7k/s. L1 slice: 20k-50k connections.

```sh
sdm gen messages --rooms 10000 --users 200000 --room-skew zipf:1.2 --count 5m --seed 42 --out msgs.csv
sdm load tcp --addr localhost:9001 --payload-file ping.txt --rps N --duration 60s --concurrency N      # connection scaling at N = 1k, 2k, 5k, 10k, 20k
```

### SLOs

| SLI | SLO |
|---|---|
| Delivery to online recipient (room of 20, same host) | p99 < 300 ms, p999 < 1 s |
| Durability | 0 acknowledged messages lost, including one gateway or storage node death |
| Ordering | strictly increasing, gap-free sequence per room after sync |
| Presence staleness | corrected within 100 s |
| Reconnect | 95% of a failed gateway's clients reconnected within 30 s without auth or session-store saturation |

### Milestones

| # | Milestone | Done when |
|---|---|---|
| 1 | Spec and extrapolation plan | target-model table reproduced; list of resources and their scaling variables |
| 2 | Message path | C-R2, C-R3 at L0; AT-C2 passes |
| 3 | Connection scaling | four or more scales measured; per-connection memory and CPU fitted; first binding limit named |
| 4 | Presence and receipts | C-R4, C-R5; AT-C3 passes |
| 5 | Failures | gateway kill and storage kill under load (AT-C1); reconnect storm with and without jitter (AT-C4) |
| 6 | Extrapolation and document | AT-C5; design doc complete |

### Acceptance tests

AT-C1 1M messages while killing one gateway and one storage node: every acknowledged id appears exactly once in the recipient's synced history; AT-C2 sequences strictly increasing and gap-free; AT-C3 presence flips within the SLO after abrupt
disconnect of N clients; AT-C4 reconnect storm meets the SLO with jitter and the report shows the unjittered peak auth request rate for comparison; AT-C5 `RESULTS.md` has the extrapolation table, predicted gateway count for 1M connections with
uncertainty factor, and the binding resource.

### Required in the design doc

Estimation: the section 5.2 target model and derivations; per-gateway capacity from your measurements; N+2 sizing. Data model: message key `(room, seq)`, memberships with watermarks, inbox cursors. Trade-offs: log-keyed-by-room versus pub/sub routing,
per-room single writer versus none, wide-column versus sharded SQL, large-room path. Failure analysis: gateway loss, storage loss, session store loss, duplicate owner (fencing), clock skew.

### Stretch

End-to-end encryption impact on server features; multi-device sync; search over history; multi-region routing.

---

## 4. Capstone 3: Event-driven analytics platform

### Scenario

Ingest clickstream events from many producers, process them as a stream (dedupe, windows, enrichment), and serve interactive analytics from an OLAP store. Correctness is exactly-once effect: the OLAP numbers equal the input, with no loss and no duplicates, despite crashes, retries and
replays.

### Requirements

| ID | Requirement |
|---|---|
| A-R1 | Ingest API validates, assigns a deterministic `event_id`, batches, and acknowledges only after durable append to the log (replication or fsync policy stated) |
| A-R2 | Stream processor dedupes, aggregates by event time with a watermark and a stated lateness policy, and writes to the OLAP store |
| A-R3 | Exactly-once effect mechanism chosen from README 6.3, with a reconciliation job verifying it by count and checksum per hour and country |
| A-R4 | Poison messages go to a dead-letter topic with reason and coordinates; they never stall a partition more than 10 s; replay after fix works |
| A-R5 | Schema evolution: add a field mid-run without downtime; old and new versions accepted |
| A-R6 | Query API serving 20 dashboard queries from the OLAP store |
| A-R7 | Overload policy for a 10x burst documented and tested (429 with Retry-After, or accept into the log) |

### Load profile

```sh
sdm gen events --count 100m --rate-per-sec 20000 --burst "at=10m,len=60s,x=10" --seed 42 --out events.csv      # L1: --count 10m
```

20k events/s sustained, 200k/s burst; about 100 B per row raw; 20 dashboard queries at 50 concurrent. Lateness: your producer shim holds 1% of events for a random 0-5 minutes (seed 1604).

### SLOs

| SLI | SLO |
|---|---|
| Ingest availability | 99.95% of valid batches acknowledged |
| Freshness | p99 < 10 s at 20k eps; back under 10 s within 5 min after the burst |
| Correctness | reconciliation difference 0 in every scenario |
| Dashboard queries | p99 < 1 s on 100M rows at 50 concurrent (L2) or the L1 equivalent with extrapolation |
| Poison handling | 100% of malformed records in the DLQ; stall under 10 s |

### Milestones

| # | Milestone | Done when |
|---|---|---|
| 1 | Pipeline at L0 | ingest to log to processor to OLAP; reconciliation job exists and passes at small scale |
| 2 | Throughput | 20k eps sustained 10 minutes at L1 with freshness p99 under 10 s |
| 3 | Exactly-once ADR and tests | AT-A1 and AT-A6 pass; ADR with rejected alternatives |
| 4 | Outage, replay, burst | AT-A2, AT-A3, AT-A4 pass with predicted-vs-measured drain time |
| 5 | Poison, schema, lateness | AT-A5 passes; late-event counter exposed |
| 6 | Document | design doc complete; queries benchmarked |

### Acceptance tests

AT-A1 five `kill -9` of the processor at random times during 10 minutes: reconciliation passes. AT-A2 OLAP outage for 3 minutes: lag drains and reconciliation passes; report max lag and drain time, predicted first as `lag / (capacity - arrival_rate)`. AT-A3 reset offsets and reprocess 10M events: table
unchanged. AT-A4 10x burst for 60 s loses nothing acknowledged. AT-A5 0.1% malformed records plus mid-run schema change. AT-A6 two producers sending the same events: counts equal the distinct set.

### Required in the design doc

Estimation: events/s, bytes/day, compressed storage using your measured ratio, partitions needed, OLAP memory for the sparse index. Data model: `event_id` choice and why, batch ledger, DLQ record, rollup tables. Trade-offs: the six mechanisms of README 6.3 compared with the failure window of each; ReplacingMergeTree eventual dedupe versus
ledger; watermark lateness from your measured late fraction; batch versus stream reconciliation. Failure analysis: the four places duplicates enter, sink outage, poison pill, consumer rebalance.

### Stretch

30-day backfill during live traffic with isolation (separate consumer group, quota, priority); rollups with HLL states; schema registry with compatibility checks.

---

## 5. Capstone 4: Resilience gauntlet

### Scenario

Take the system among capstones 1-3 you can run most confidently (the marketplace is richest) at L1 baseline load, and run a fixed schedule of ten failure scenarios from one script in 90-120 minutes.

### Requirements

| ID | Requirement |
|---|---|
| G-R1 | Hypotheses (numeric: user-visible effect, predicted TTD, TTM, TTR, error rate, data-loss window) for all ten scenarios committed before the run |
| G-R2 | One scenario runner emits a timeline JSON; per-scenario results computed from the timeline and the load report |
| G-R3 | Alerts tied to the SLOs exist and are the way TTD is measured |
| G-R4 | After each scenario a verification step checks data (checksum, invariants) and resets state |
| G-R5 | Fixes for every gap, then rerun of failed scenarios; both runs retained |
| G-R6 | A blameless postmortem for the worst scenario (`templates/postmortem.md`) and runbooks for the three most likely failures (`templates/runbook.md`) |

### The ten scenarios (summary; full table in README 7.2)

1 node loss (app node, DB replica, broker); 2 network partition (app to DB, app to cache) via `sdm proxy` `partition`; 3 slow disk (device throttle or fsync pressure; state which); 4 replica lag via `pg_wal_replay_pause` or `bandwidth_kbps`; 5 thundering herd (`FLUSHALL` plus a
spike profile); 6 poison message; 7 DNS failure; 8 certificate expiry (simulated); 9 region loss (two compose projects with a proxied link); 10 bad deploy (`error_rate`, latency regression, `fail_mode crash_after:N`, incompatible migration). Recommended order: 1, 4, 2, 5, 3, 7, 8, 6, 10, 9.

### SLOs (per scenario)

Defined by your system's capstone SLOs; additional gauntlet SLOs: TTD at most 2 minutes for every scenario with an alert; no data loss or duplication beyond the stated window; recovery without manual restart for scenarios 2, 5, 7; rollback under 5 minutes for scenario 10.

### Scoring (10 points per scenario, 100 total; pass at 70)

Hypothesis written beforehand and numeric (2); detected by an alert, not by you watching (2); user impact within hypothesis or the surprise explained (2); no data loss or duplication beyond the stated window (2); runbook step or code/config fix produced for every gap (2).
Expect to fail at least three scenarios on the first run; the second run of those must raise the total to 70 or more.

### Milestones

| # | Milestone | Done when |
|---|---|---|
| 1 | Hypotheses and runner | ten hypothesis rows committed; runner dry-run prints the timeline |
| 2 | Scenarios 1, 4, 2, 5 | results with TTD/TTM/TTR and verification (lab schedule A) |
| 3 | Scenarios 3, 7, 8 | substitutes documented (lab schedule B) |
| 4 | Scenarios 6, 10, 9 | results and RPO/RTO numbers (lab schedule C) |
| 5 | Fix and rerun | failed scenarios rerun; both runs retained |
| 6 | Report | `RESULTS.md` gauntlet section, postmortem, three runbooks |

### Acceptance tests

AT-G1 `scenarios/run-gauntlet.sh --dry-run` prints ten ordered scenarios with their injection commands; AT-G2 a full run emits a timeline and a per-scenario table with every column populated; AT-G3 verification exits 0 after each scenario (or records the violation); AT-G4 the report lists at least three
first-run misses and the fixes; AT-G5 the second run scores at least 70.

### Required in the design doc

Failure analysis becomes the center: for each of the ten scenarios, detection, blast radius, impact, mitigation, tested (yes with link) or paper-only; capacity plan with N-1 headroom; rollout section describing canary and rollback used in scenario 10.

### Stretch

Randomized chaos schedule for 4 hours; error-budget policy deciding when to freeze deploys; game day with a peer who injects the faults without telling you the order.

---

## 6. Design-review checklist (apply to every capstone design doc)

Run the review one week after writing, reading the document cold; use `templates/review-checklist.md` as the base. Roles: author, driver (owns checklist and clock), 1-3 reviewers (data, operations, security), scribe. Format: 15 minutes silent reading, 45 minutes questions in checklist order, outputs recorded as
blocking concerns, non-blocking suggestions, open questions with owner and date, and decisions captured as ADRs. A review is complete when every row below has a written answer in the document or a named open question.

| # | Lens | Questions with written answers | Evidence to point at |
|---|---|---|---|
| 1 | Requirements traceability | Every requirement maps to a mechanism and vice versa; unstated requirements (consistency, retention, regions, tenancy) listed; non-goals explicit | requirement-to-component table |
| 2 | Single points of failure | Remove each box and link in turn, including DNS, CA, secrets store, deploy pipeline, a single leader, a shared queue, a human | SPOF table with mitigations or accepted risk |
| 3 | Data-loss windows | Per datastore: durability setting, RPO, backups with a tested restore, what an acknowledged write promises | restore test log, replication lag measurement |
| 4 | Consistency | Per operation: read-your-writes, monotonic reads, linearizability need; writer conflict and resolution | consistency table |
| 5 | Failure domains | What shares fate (host, rack, zone, region, library version, config source, certificate, quota, deploy); blast radius of a bad request, tenant, deploy | blast-radius table |
| 6 | Capacity | Peak, burst, growth; saturation point of the first bottleneck; behavior past it; N-1 capacity | load-latency curve, knee |
| 7 | Cost | Monthly cost by component; top driver; cost per request; what scales with data versus traffic; half-budget plan | cost sheet |
| 8 | Security | Trust boundaries, authN/Z per hop, secrets, tenant isolation, PII inventory and deletion path, abuse cases | boundary diagram, STRIDE table |
| 9 | Operability | SLIs, burn-rate alerts, dashboards, runbooks for top failures, deploy and rollback, tracing a single request | alert rules, runbooks |
| 10 | Migration | Path from the current system with no downtime (dual write or CDC, backfill, verification, cutover, rollback) and the next migration after this one | migration plan |

Reviewer behavior: ask questions that expose a decision; separate correctness (blocking) from taste (non-blocking); ask for numbers when you hear adjectives; check the design handles its own success (10x users, 100x data); look for the missing alternative (a doc that considered one option assumed rather than decided).
Self-review score: for each row, 0 (no answer), 1 (answer without evidence), 2 (answer with evidence), 3 (answer, evidence, and a tested failure); total out of 30; 24 or more is review-ready.
