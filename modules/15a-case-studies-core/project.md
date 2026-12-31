# Module 15a project: A link platform (shortener + limiter + ID service + notifications)

Time budget: 3-4 working days after the labs. Language, framework and stores are your choice. Everything is specified by observable
behavior; every number is measured with `sdm`. The design document is graded as heavily as the code.

## 1. Scenario

You run a link-shortening product, "Linkly", with a public API for businesses. Three pressures arrived at once: customers want
per-link analytics; one abusive tenant took the create endpoint down last month; and every new link needs an ID that is unique
across a growing fleet of services. Build the platform as four cooperating services with explicit failure behavior:

* **Shortener** (create, redirect, stats), the core product.
* **Limiter** (rate limiting as a service) in front of create and stats; redirects are limited only per IP at a generous rate.
* **ID service** (Snowflake-style) used by the shortener for link ids, click-event ids and idempotency records.
* **Notifier** that emails or pushes (a fake provider via `sdm backend`) "link blocked", "quota reached" and a daily digest, with priorities.

## 2. Requirements

Functional (testable):

| ID | Requirement |
|---|---|
| F1 | `POST /v1/urls {long_url, alias?, expires_at?}` returns `201 {code}`; same `Idempotency-Key` returns the same code; duplicate alias returns 409 |
| F2 | `GET /{code}` returns 302 with `Location`; unknown 404; expired or blocked 410 |
| F3 | `GET /v1/urls/{code}/stats?from=&to=&granularity=hour` returns clicks and approximate uniques; data visible within 60 s |
| F4 | `DELETE /v1/urls/{code}` blocks the link; redirects stop within 5 s everywhere |
| F5 | Codes are 7 characters base62 and not enumerable by sequence (keyed bijection or random pool) |
| F6 | Limiter: `POST /v1/check {rule, key, cost}`; rules for `create` (per tenant, token bucket), `stats` (per tenant), `redirect` (per IP); rules reloadable at runtime without restart |
| F7 | ID service: `GET /v1/ids?count=N` returns N unique 63-bit time-ordered ids; worker ids leased with expiry |
| F8 | Notifier: `POST /v1/notifications` with `Idempotency-Key`, priority `critical|transactional|bulk`, per-user cap of 3 bulk per day |
| F9 | Blocking a link sends a `transactional` notification to its owner exactly once |
| F10 | A daily digest of clicks is generated as a `bulk` campaign for 100,000 owners and paced to the provider ceiling |

## 3. Load profile and data

```sh
sdm gen urls   --count 5m --dup-rate 0.1 --seed 150 --out urls.csv            # pre-load: 5M links (quick path: 1M)
sdm gen users  --count 100k --seed 151 --out owners.csv                       # owners / tenants
sdm gen trace  --kind shortener --rate-per-sec 2000 --duration 300s --seed 152 --out trace.csv
```

Phases (each run with `--warmup 10s --report json --out FILE`):

1. **Steady:** `--trace trace.csv --rps 2000 --duration 300s`.
2. **Create-heavy:** POST creates at 300 rps while redirects run at 2,000.
3. **Abusive tenant:** one tenant offers 3,000 create rps for 60 s; others unaffected.
4. **Spike:** `--rps-profile "0s:500,30s:500,45s:6000,75s:6000,90s:500"`.
5. **Campaign:** 100,000 digest notifications submitted in 10 s while 50 critical notifications per second flow.

Fake provider: `sdm backend --port 9101 --name mail` with `max_concurrent=50`, lognormal latency mean 150 ms (ceiling about 333/s).

## 4. SLOs

| ID | SLO | Measure |
|---|---|---|
| S1 | Redirect p99 under 25 ms at 2,000 rps with hit ratio over 90%; availability over 99.9% in phase 1 | `sdm load` |
| S2 | Create p99 under 80 ms at 300 rps; zero duplicate codes across 5M pre-loaded plus 100k created | `SELECT code, count(*) ... HAVING count(*) > 1` |
| S3 | Abusive tenant limited to its rule (within 5%) and other tenants' create p99 unaffected (under 1.2x of baseline) in phase 3 | per-tenant status counts |
| S4 | Limiter check added p99 under 3 ms at 5,000 checks/s | load on `/v1/check` |
| S5 | ID service: zero duplicates in 10M ids; 200k ids/s per instance in-process; backward clock of 3 ms absorbed, 50 ms refused with a metric | script |
| S6 | Block propagation under 5 s p99 after `DELETE` (probe: poll the redirect on all instances) | probe |
| S7 | Critical notifications p99 under 3 s during the campaign; 0 critical dropped; accepted = delivered + dead-lettered + suppressed | counts |
| S8 | Stats counts within 1% of the trace ground truth after 60 s | compare |
| S9 | Recovery: after killing Redis for 60 s at 500 rps, error rate under 1% and p99 under 150 ms during the outage; back to baseline p99 within 2 minutes of recovery | `--interval 1s` series |

## 5. Milestones

| # | Milestone | Done when |
|---|---|---|
| M1 | ID service | S5 passes; lease-expiry test (pause a worker past its lease; it stops issuing); documented bit layout and capacity |
| M2 | Shortener core | F1, F2, F5, S1, S2 on the pre-loaded dataset; cache with TTL jitter, negative cache, single-flight |
| M3 | Limiter | F6, S3, S4; token bucket atomic (script or equivalent); explicit fail mode per rule; tests: race (10,000 concurrent at burst 1,000 admit exactly 1,000), two-instance accuracy |
| M4 | Analytics pipeline | F3, S8, F4/S6; clicks leave the redirect path asynchronously with a bounded buffer; stats from rollups; HLL or documented approximation |
| M5 | Notifier | F8, F9, F10, S7; separate queues, dedup, breaker, retries with jitter, dead-letter queue |
| M6 | Failure gauntlet | Section 7 executed with a log; S9 passes |
| M7 | Design doc | Section 8 complete, with the measurements as evidence |

## 6. Acceptance tests

1. **Idempotent create:** 1,000 creates with 500 distinct idempotency keys sent twice return 500 distinct codes.
2. **Alias race:** 200 concurrent creates with the same alias: one 201 and 199 409.
3. **Code space:** no code in the first 1,000 created is predictable from the previous (document the test: differences are not constant).
4. **Limit accuracy:** rule 1,000/s burst 2,000 for one tenant; offered 5,000/s for 60 s through 2 limiter instances; admits 1,000 +/- 5% per second after the burst.
5. **Noisy neighbor:** run phase 3; compare other tenants' p99 with baseline.
6. **Block:** block a link, poll all redirect instances every 100 ms; it flips to 410 in under 5 s; the owner gets exactly one notification even if the block request is retried 5 times.
7. **Notification invariants:** submit 10,000 duplicates; 10,000 deliveries. Provider at 50% errors for 30 s: no loss after recovery.
8. **Spike:** phase 4: p99 recovers within 30 s after the spike; no unbounded queue growth (queue depth plateaus).
9. **Cold cache:** flush Redis at 2,000 rps; DB reads do not exceed a stated bound (admission control); no stampede on the top-10 codes.
10. **Restart:** kill and restart each service in turn during phase 1; the combined error rate over the run stays under 0.5%.

## 7. Failure gauntlet (required)

Run in this order under phase 1 load; record detection (metric or log line you would alert on), user impact, time to recover.

| Drill | Inject | Expect |
|---|---|---|
| G1 | `docker stop` Redis (cache) 60 s | DB reads rise about 10x; admission control sheds; limiter fails per its fail mode; recover |
| G2 | `sdm proxy` latency 300 ms + jitter on DB | p99 and connection pool behavior; timeouts fire; no retry storm (budget) |
| G3 | `sdm proxy` blackhole to the click queue | redirects unaffected; buffer bounded; events dropped or spooled per policy; counted |
| G4 | Kill the ID service | creates continue on leased blocks for N seconds, then fail with a clear error; recovery |
| G5 | Clock step back 20 ms on one ID instance | refused or waited; metric emitted; no duplicates |
| G6 | Provider `fail_mode=hang` on the notifier | breaker opens; critical goes to the backup provider; queue age bounded |
| G7 | Limiter's Redis down | fail-open for redirects, fail-closed for create (documented per rule); effect measured |
| G8 | Two limiter nodes with different rule versions | skew detected by gauge; behavior bounded |

## 8. Deliverables

1. Code, a compose file or scripts that start everything, and a README with the exact commands that reproduce each SLO and drill.
2. `design.md` per `templates/design-doc.md`, with these specifics:

| Heading | Must contain |
|---|---|
| 1 Summary | the four services and the three headline decisions (code allocation, limiter algorithm and fail modes, notification isolation) |
| 2 Requirements | F1-F10 and S1-S9 traced; non-goals (link preview, billing-grade metering, multi-region) |
| 3 Estimation | derivations for 100M creates/day: QPS, storage over 5 years, code-space occupancy, cache size from `sdm sim cache`, limiter shard count, notification provider ceiling and campaign duration |
| 4 API | all endpoints, status codes, idempotency, 301 versus 302 reasoning |
| 5 Data model | ERDs (Mermaid) for mappings, clicks and rollups, rules, notifications; keys derived from access patterns |
| 6 Architecture | flowchart and sequences for create, redirect (hit and miss), block propagation, campaign |
| 7 Trade-offs | at least four, including code allocation approaches, token bucket versus sliding window, queue topology, sync versus async analytics |
| 8 Failure analysis | all G1-G8 with measured numbers, plus three paper-only failures |
| 9 Capacity plan | measured ceilings next to predictions; first bottleneck at 3x and 10x |
| 10 Rollout | launching with existing links; canary; kill switches for limiter and campaign |
| 11 Open questions | at least three |

## 9. Rubric

Score each 0-3; 36 maximum; 28 is passing.

| Criterion | 1 | 2 | 3 |
|---|---|---|---|
| Estimation | Missing arithmetic | Correct, with assumptions | Sanity-checked against measured single-node ceilings; sensitivity stated |
| Correctness (uniqueness, atomicity, idempotency) | Tested only in the happy path | Concurrency tests for alias, limiter and dedup pass | Plus fault-injected variants (restart, retry) pass |
| Hot-path performance | Averages only | p99 SLOs met on the pre-loaded dataset | Saturation point found and explained |
| Caching and skew | No hot-key story | TTL jitter, negative cache, single-flight | Plus measured stampede before/after and L1 or hot-key mitigation |
| Limiter design | Single instance only | Shared state, atomic, fail modes explicit | Plus lease-based heavy-key path or measured over-admission bound |
| Isolation | One queue | Separate queues and pools | Plus measured head-of-line blocking comparison |
| Failure handling | Paper only | G1-G8 executed | Plus alert thresholds and runbook derived from observed numbers |
| Documentation | Hard to follow | Template headings complete | A reviewer can reproduce every number without help |

## 10. Stretch goals

1. Add a Bloom filter in front of the database for 404 scanners and measure the DB read reduction with a random-code scan.
2. Replace Redis for limiter state with local leases for heavy tenants; report the observed over-admission against the bound.
3. Implement a 3-node KV store (Lab 3) as the mappings store and compare create and redirect p99 with Postgres.
4. Add UUIDv7 as an alternative ID mode and measure index growth against Snowflake ids.
5. Multi-region story on paper: regional budgets for the limiter, redirect at the edge, and what is lost.
