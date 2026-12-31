# Design review checklist

<!--
Use this to review a design document (yours after a cooling-off period, a peer's, or a case study answer).
For each item answer: Yes / No / N/A, with a note. Any "No" must become either a fix or an explicitly
accepted risk in the design doc's Open questions. Score at the end.
Reviewing tip: first read for the story (do the requirements, estimates and architecture agree?), then audit
section by section, then attack it: pick the five likeliest failure scenarios and see whether the doc answers them.
-->

| Field | Value |
|---|---|
| Document reviewed | |
| Reviewer | |
| Date | |
| Verdict | Approve / Approve with changes / Needs rework |

## 1. Requirements

- [ ] Functional requirements are testable and prioritized; scope and non-goals are explicit.
- [ ] Non-functional requirements are numeric: scale, latency percentile, availability, durability (RPO), recovery (RTO), consistency.
- [ ] Assumptions are written down, with a sense of which are riskiest.
- [ ] Users, traffic shape (peaks, bursts, seasonality) and growth are described.
- [ ] The consistency needs per data item are stated (what must be strongly consistent, what may be stale, by how much).

## 2. Estimation

- [ ] QPS average and peak, storage, bandwidth, and cache sizing are derived, not asserted.
- [ ] Units are present and arithmetic is correct (spot-check at least two numbers).
- [ ] The estimates drive decisions (for example, why sharding is or is not needed).
- [ ] A sensitivity check exists: what if the numbers are 10x?

## 3. API

- [ ] Operations map to requirements; naming and resource model are consistent.
- [ ] Idempotency and retry safety are defined for every write.
- [ ] Pagination, filtering and limits are bounded; no unbounded responses.
- [ ] Errors, status codes and rate limits are specified; clients know which errors to retry.
- [ ] Versioning and backward-compatible evolution are addressed.
- [ ] Authentication and authorization are specified per endpoint.

## 4. Data model

- [ ] ERD (or equivalent) has correct cardinalities, keys and constraints.
- [ ] Access patterns are listed and each is served by an index or key; no unexplained full scans.
- [ ] Normalization level is justified; each denormalization has a stated reason and a plan to keep it consistent.
- [ ] Choice of store matches workload (OLTP/OLAP, key-value/document/relational/wide-column, search).
- [ ] Key design: no hot keys or sequential-key hotspots; shard/partition key justified; ID scheme appropriate.
- [ ] Schema migration, retention, archival and deletion (including privacy deletion) are covered.
- [ ] Transaction boundaries and isolation needs are identified; invariants are enforced somewhere.

## 5. Architecture

- [ ] A diagram exists and matches the text; every arrow has a protocol and a purpose.
- [ ] Each component's responsibility, state, and scaling axis is clear; stateless where possible.
- [ ] No unexamined single points of failure.
- [ ] Synchronous vs asynchronous boundaries are chosen deliberately; queues are bounded; backpressure exists.
- [ ] Caching: what is cached, TTL/invalidation, stampede protection, behavior on cache failure.
- [ ] Ordering, delivery semantics and duplicate handling are stated for messaging.
- [ ] Complexity is proportionate: nothing added without a requirement that demands it (no resume-driven design).

## 6. Trade-offs

- [ ] At least three significant decisions are explained with alternatives and criteria.
- [ ] Trade-offs reference requirements and numbers, not preference.
- [ ] The design says what it gives up, and what would trigger a rethink.

## 7. Reliability and failure analysis

- [ ] Each component's failure mode is analyzed: detection, blast radius, mitigation, recovery.
- [ ] Network partition, slow dependency and overload (not only crash) are considered.
- [ ] Timeouts, retries with backoff and jitter, retry budgets, circuit breakers and bulkheads are specified where relevant.
- [ ] Load shedding or graceful degradation exists; behavior at 2x and 10x peak is described.
- [ ] Data durability and backups: restore has been tested and RPO/RTO met.
- [ ] Failover is automated or documented with times; split-brain is prevented (quorum, fencing).
- [ ] Recovery behavior is safe (no thundering herd, cold-cache stampede, or backlog meltdown).

## 8. Security, privacy and multi-tenancy

- [ ] Threat model or equivalent: trust boundaries, entry points, sensitive data.
- [ ] AuthN/Z model, secrets handling, encryption in transit and at rest.
- [ ] Tenant isolation and noisy-neighbor limits (quotas, per-tenant rate limits) if multi-tenant.
- [ ] PII handling, retention, deletion and audit logging.
- [ ] Abuse cases: scraping, enumeration, replay, amplification.

## 9. Observability and operations

- [ ] SLIs/SLOs defined; metrics, logs and traces cover each critical path; golden signals (latency, traffic, errors, saturation).
- [ ] Alerts are actionable, tied to SLO burn, and link to runbooks.
- [ ] Capacity plan includes headroom, N+1/zone loss, growth and the first bottleneck.
- [ ] Operational procedures (deploy, rollback, scale, failover, backup/restore) are documented.

## 10. Rollout and evolution

- [ ] Migration path, backfill and dual-run strategy; backward-compatible changes in order.
- [ ] Canary or staged rollout, abort criteria, and rollback were thought through.
- [ ] Feature flags and kill switches for risky parts.
- [ ] Cost is estimated and the dominant cost driver is identified.

## 11. Evidence

- [ ] Claims are backed by measurements (command, seed, result) or cited references.
- [ ] Load tests are open-loop and include a breaking point, not only the happy rate.
- [ ] Failure tests actually injected failures (kill, delay, partition) and recorded outcomes.
- [ ] Open questions are listed with owners and ways to resolve them.

## Attack round (reviewer exercise)

Write the five most plausible ways this design fails in production. For each, find where in the document it is
addressed (or note the gap).

| # | Scenario | Addressed in section | Gap? |
|---|---|---|---|
| 1 | A hot key / hot partition receives 50% of traffic | | |
| 2 | The primary database fails during peak | | |
| 3 | A dependency becomes slow (not down) | | |
| 4 | A bad deploy ships a data-corrupting bug | | |
| 5 | Traffic suddenly rises 10x | | |

## Scoring

Score each area 0 (absent), 1 (weak), 2 (adequate), 3 (strong).

| Area | Score (0-3) | Notes |
|---|---|---|
| Requirements | | |
| Estimation | | |
| API | | |
| Data model | | |
| Architecture | | |
| Trade-offs | | |
| Failure analysis | | |
| Security | | |
| Observability and capacity | | |
| Rollout | | |
| Evidence | | |
| **Total (max 33)** | | |

Interpretation: 28-33 ready to build; 22-27 approve with changes; 15-21 needs significant rework; under 15
return to requirements and estimation.

## Findings

| # | Severity (blocker / major / minor / nit) | Section | Finding | Suggested change |
|---|---|---|---|---|
| 1 | | | | |
