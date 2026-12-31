# Module 15b project: A ticketing platform that survives its own on-sale

Time budget: 4-5 working days after the labs. Language and stores are your choice; requirements are observable behavior. The design
document is graded equally with the running system.

## 1. Scenario

"Stagehand" sells tickets for live events. On-sale moments are brutal: 2 million fans arrive within a minute for 50,000 seats, they refresh the seat map
five times each, bots hammer the API, and payments must never charge a customer for a seat they did not get (or sell a seat twice). The business also wants search-engine-fast event pages worldwide, a
back office that expires holds and sends reminder emails on schedule, and a second region for disaster recovery.

You are building the slice that composes four advanced designs from module 15b:

* **Flash-sale reservation** (design 9): holds, per-user limits, waiting room, zero oversell.
* **Payments** (design 1): idempotent charges, a double-entry ledger, UNKNOWN outcomes, reconciliation.
* **Scheduler** (design 4): expiring holds, reminders and a nightly reconciliation job, with leases and fencing.
* **Cache and delivery** (design 8): event pages and the seat map served from cache with stampede protection.

A fifth, optional, thread is **multi-region** (design 10) as a stretch.

## 2. Requirements

| ID | Requirement |
|---|---|
| R1 | `GET /v1/events/{id}/seatmap` returns a snapshot (up to 2 s stale) with an ETag; served from cache; sold-out events answer in under 50 ms |
| R2 | `POST /v1/events/{id}/queue` admits users to the buyable state at a configured rate (waiting room); admission tokens are signed and expire |
| R3 | `POST /v1/holds` (Idempotency-Key, admission token, seats or section+qty) returns 201 with `hold_id` and `expires_at` (10 min), 409 if taken, 410 if sold out; per-user limit (default 4) |
| R4 | `POST /v1/holds/{id}/confirm` with a payment reference creates an order exactly once; 410 if the hold expired |
| R5 | `POST /v1/payments` (Idempotency-Key) authorizes and captures via a toy PSP; PSP timeouts produce `UNKNOWN` and are resolved by querying the PSP with the same deterministic reference |
| R6 | A hold that expires returns its seats to inventory within 10 s; reminders email at T-24 h as `bulk` jobs paced to the provider |
| R7 | A ledger records every capture, refund and fee as balanced transactions; an invariant checker runs every 5 s |
| R8 | A reconciler diffs a PSP settlement CSV against the ledger and classifies exceptions (missing, extra, amount mismatch) |
| R9 | Operator endpoints: `POST /admin/events/{id}/pause`, `/open`, and `GET /admin/events/{id}/stats` (sold, held, available, queue length) |

## 3. Load profile and data

```sh
# Users and event inventory
sdm gen users --count 200k --seed 1550 --out users.csv                      # fans (quick path: 50k)
# 50,000 seats: sections A-J, 5,000 seats each; seat id = section * 100000 + n  (your seeding script; deterministic)
# Background mix on other events
sdm gen trace --kind catalog --rate-per-sec 2000 --duration 5m --seed 1551 --out base.trace
# The spike (open loop; each line is /v1/holds?... with Idempotency-Key supplied via header or query ref)
sdm load http --url http://localhost:8700 --method POST --path-file holds.txt --rps-profile "0s:200,5s:20000,35s:20000,40s:300" --duration 45s --warmup 3s --concurrency 2000 --report json --out spike.json
```

Seat-map reads at 5x refresh: 10M requests over 60 s from 2M users = 167k req/s average (about 300k/s peak). Use `--rps-profile` up to the rate your machine
can generate (it is fine to run the scaled variant: 50k seats stays, offered load capped at 20k rps; document it). PSP: `sdm backend --port 8300` with lognormal latency mean 80 ms and `error_rate` 0.05, behind
`sdm proxy --listen :8301 --upstream localhost:8300 --admin :8391`.

## 4. SLOs

| ID | SLO | Measure |
|---|---|---|
| S1 | Oversold seats = 0 at every sampled instant; `sold + held + available = total` | SQL checks each second |
| S2 | Seat-map p99 under 200 ms under the spike; over 95% of seat-map requests never reach the database | report plus DB counters |
| S3 | Hold p99 under 300 ms for admitted users; sold-out responses p99 under 50 ms after the flag flips | per-status latency from the report |
| S4 | No customer is charged without an order, and no order exists without a captured payment (after reconciliation within 60 s); zero duplicate charges per idempotency key | reconciler plus PSP stats |
| S5 | Expired holds return to inventory within 10 s (p99) | probe |
| S6 | Ledger invariants hold at all times (0 unbalanced transactions); reconciler finds exactly the injected defects | checker, reconciler output |
| S7 | After a kill -9 of any single service during the spike, no seat is lost or double-sold, and the system returns to baseline p99 within 60 s | restart drill |
| S8 | A scheduler dispatcher or worker failure causes 0 lost jobs and 0 duplicate effects (fencing) | job table checks |

## 5. Milestones

| # | Milestone | Done when |
|---|---|---|
| M1 | Inventory core | R3 and R4 with the atomic conditional update; S1 under a 10k-attempt burst; per-user limit enforced |
| M2 | Waiting room and cache | R1, R2, S2, S3; stampede test on seat-map TTL expiry: one origin fetch per cache node |
| M3 | Payments and ledger | R5, R7, S4, S6; PSP timeouts, kill -9 between PSP response and commit |
| M4 | Scheduler | R6, S5, S8; lease plus fencing; hold expiry via `SKIP LOCKED` batches; reminder campaign paced |
| M5 | Reconciliation | R8: three-way classification; reproducible defects |
| M6 | Failure gauntlet and observability | Section 7; dashboards or logs showing oversell check, queue depth, PSP state counts, lateness |
| M7 | Design doc | Section 8 complete with measurements |

## 6. Acceptance tests

1. **Oversell.** 200k attempts in 30 s for 10,000 units of one section: exactly 10,000 holds, 0 oversold; no user above the limit; each idempotency key takes at most one unit.
2. **Hold expiry.** Create 5,000 holds with a 20 s TTL, never confirm; all seats are available again within 30 s (TTL plus 10 s) and re-holdable.
3. **Idempotent confirm.** Confirm the same hold 50 times concurrently with one key: one order, one charge.
4. **Payment unknown.** `blackhole` the PSP proxy for 30 s while confirming 500 holds: every payment ends `CAPTURED` or `FAILED` within 120 s of recovery; none remains `UNKNOWN`; no hold is released while its payment is `UNKNOWN`.
5. **Crash consistency.** Three `kill -9` rounds on each service under load: S1 and S6 hold; no payment stuck over 60 s.
6. **Reconcile.** Inject 0.1% defects into a settlement file (missing, extra, amount mismatch); the reconciler reports exactly the injected set with correct classes.
7. **Fencing.** Pause a scheduler worker with SIGSTOP past its lease: its late completion is rejected (409) and the effect appears once.
8. **Stampede.** Expire the seat-map key under 5k rps: the database sees at most one query per cache node.
9. **Cold cache.** Flush the cache at the peak: DB reads stay below your stated bound (admission control) and sold-out detection still takes under 50 ms.
10. **Waiting room fairness.** With 200k users in the queue and a rate of 2,000 admits/s, 95% of admissions are within 10% of arrival order (document the metric).

## 7. Failure gauntlet

| Drill | Inject | Record |
|---|---|---|
| G1 | Postgres primary restart (`docker restart`) during the spike | detection, errors, time to recover, S1 intact |
| G2 | Cache cluster loss (`redis` stop) | DB read rate, p99, admission control engaged |
| G3 | PSP `latency_ms` 3,000 then `drop_rate` 0.3 then `blackhole` | breaker, UNKNOWN count, hold TTL behavior |
| G4 | Scheduler dispatcher killed mid-batch | late hold releases, no loss |
| G5 | Clock skew on one app node (+30 s) | where time is used, fix to DB time |
| G6 | A hot event page (single cache key) at 100k rps | L1 and request collapsing |
| G7 | Duplicate delivery of PSP webhooks (at-least-once, out of order) | idempotent handling by event id and state machine |
| G8 | Poison reminder job that always fails | DLQ after 3 attempts; others unaffected |

## 8. Deliverables

1. Runnable system (compose or scripts) and a README with commands reproducing every SLO and drill.
2. `design.md` per `templates/design-doc.md`. Required specifics:

| Heading | Must contain |
|---|---|
| 1 Summary | the four mechanisms and why each hot spot is handled where it is |
| 2 Requirements | R1-R9, S1-S8 traced; non-goals (fraud, tax, seat-selection UI) |
| 3 Estimation | requests per second at the spike, share served from cache, DB write ceiling per row via `1/hold_time` measured, queue admit rate versus drain time, ledger lines per day, scheduler fires per second |
| 4 API | all endpoints, status codes, idempotency, Retry-After usage |
| 5 Data model | ERD (events, sections, seats, holds, orders, payments, attempts, ledger accounts and lines, jobs); the keys chosen per access pattern |
| 6 Architecture | Mermaid diagram plus sequence diagrams for hold, confirm and payment UNKNOWN resolution |
| 7 Trade-offs | at least four: interactive lock vs conditional update vs buckets; gate or queue vs none; sync vs async confirm; per-seat vs section+quantity inventory |
| 8 Failure analysis | G1-G8 measured plus three paper failures |
| 9 Capacity plan | measured ceilings versus the estimate; what breaks first at 3x and 10x |
| 10 Rollout | dark launch, load test at 25/50/100% of the on-sale, kill switch (pause) |
| 11 Open questions | at least three |

## 9. Rubric

36 points; 28 passes.

| Criterion | 1 (weak) | 2 (solid) | 3 (excellent) |
|---|---|---|---|
| Correctness under contention | Oversell possible | DB predicate proves S1 under burst and crash | Plus invariant checker in production mode and tested corruption alerts |
| Idempotency and payment states | Retries double-charge | Deterministic PSP reference; UNKNOWN resolved | Plus webhook dedup and cross-state transitions proven by tests |
| Hot-spot handling | One row, one lock | Conditional update and cache with single-flight | Plus bucketing or waiting room measured against alternatives with numbers |
| Scheduler and leases | Cron plus hope | `SKIP LOCKED`, leases, fencing tests | Plus misfire policy and lateness SLO measured through bursts |
| Cache design | TTL only | Stampede and cold cache handled | Plus tier arithmetic and keying hygiene |
| Failure testing | Paper | G1-G8 executed | Plus runbooks and alert thresholds from observed values |
| Estimation | Missing | Derived and sanity-checked | Sensitivity analysis names the 3x-wrong assumption |
| Documentation | Hard to follow | Template complete | Reproducible by a stranger |

## 10. Stretch goals

1. Add a second region with escrowed seat blocks (design 10): each region sells its block during a partition; measure convergence and oversell (must be 0).
2. Per-seat versus section+quantity inventory: implement both and compare contention.
3. Build the CDN tier for event pages: origin shield with request collapsing and versioned asset URLs; measure origin offload.
4. Add fraud-friendly rate limiting (module 15a limiter) on the queue endpoint and show bot throughput capped.
5. A chaos schedule: run G1-G8 in random order during a 30-minute soak and report any SLO breach.
