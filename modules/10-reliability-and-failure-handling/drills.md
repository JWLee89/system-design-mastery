# Module 10 drills: reliability and failure handling

Pencil, paper and a calculator. Each drill has a worked answer; commit to your own answer **before** opening it. Every number below was computed twice (once by hand, once in a shell). Where a drill says "measure", it points at a lab. Section references (for example "section 6.2") are to `README.md`. Do section A on day 1, B on day 3, C on day 5, D on day 6 (see the day plan).

Conventions: a 30-day month is 43,200 minutes or 2,592,000 seconds. A year is 365 days.

## A. Availability arithmetic and error budgets

### Drill A1. Nines in minutes

How much downtime per 30 days does 99.95% allow? How much per year does 99.99% allow? At 99.99%, how many 25-minute human-mediated recoveries fit in a month?

<details><summary>Answer</summary>

* 99.95%: 0.0005 x 43,200 min = **21.6 min** per 30 days.
* 99.99% per year: 0.0001 x 525,600 min = **52.56 min**.
* 99.99% per 30 days: 0.0001 x 43,200 = 4.32 min. One 25-minute recovery uses 25 / 4.32 = 5.8 months of budget in a single incident. Zero fit.

Takeaway (section 3.1): above about 99.9% the recovery path cannot contain a human; it must be automatic (failover, breaker, automated rollback).
</details>

### Drill A2. Composite availability

Your service is 99.99% available by itself. It has three hard dependencies at 99.95% each, all failing independently. (a) What is the best availability you can promise if every call needs all three? (b) How many minutes per 30 days is that? (c) Can you promise 99.9% with two hard dependencies instead of three? With one? (d) What design change makes a 99.9% promise credible with three dependencies?

<details><summary>Answer</summary>

(a) 0.9999 x 0.9995^3 = 0.9999 x 0.99850 = **0.99840** (99.84%).
(b) (1 - 0.99840) x 43,200 = 0.0016 x 43,200 = about **69 min**.
(c) Two hard dependencies: 0.9999 x 0.9995^2 = 0.99890 (99.89%). That is just under 99.9%, so no. One hard dependency: 0.9999 x 0.9995 = 0.99940 (99.94%): yes, with 0.04 percentage points of margin (about 17 min per month).
(d) Convert at least two of the three from hard to soft: a cache with stale-if-error, a default value, or an async path (section 10.2). The SLO is then a commitment to *mask* dependency failures, and the cost is the fallback you must build and exercise. Note that adding replicas of *your own service* does nothing here; the ceiling comes from the dependencies.
</details>

### Drill A3. Redundancy with correlated failure

Two replicas, each 99.9% available. (a) Availability if failures are fully independent. (b) If 30% of each replica's downtime is common-mode (shared bug, config, deploy), using the floor `1 - c(1 - a)`. (c) If failover takes 30 s and happens 4 times a month, what is the availability ceiling from failover time alone?

<details><summary>Answer</summary>

(a) 1 - 0.001^2 = 1 - 0.000001 = **99.9999%** (about 2.6 s per 30 days).
(b) 1 - 0.3 x 0.001 = 1 - 0.0003 = **99.97%** (about 13 min per month). Correlation, not the formula, sets the answer: the independent term is negligible next to the common-mode term.
(c) 4 x 30 s = 120 s; 120 / 2,592,000 = 0.0046%. Ceiling = **99.9954%**.

So the realistic figure is bounded by the smaller of (b) and (c): 99.97%. Three replicas would not improve it; reducing the common-mode fraction (staged rollout, diversity) would.
</details>

### Drill A4. Error budget and burn rate

SLO: 99.9% good requests over 30 days. Steady traffic is 100 requests/s. (a) Total requests in the window and the error budget in requests. (b) A bad deploy makes 5% of requests fail for 20 minutes before rollback. How many failures, what fraction of the monthly budget, and what burn rate? (c) At that burn rate, how long until the whole budget is gone?

<details><summary>Answer</summary>

(a) 100 x 86,400 x 30 = **259,200,000** requests. Budget = 0.001 x 259,200,000 = **259,200** failures.
(b) 100 req/s x 1,200 s = 120,000 requests; 5% = **6,000 failures**. 6,000 / 259,200 = **2.3%** of the monthly budget. Burn rate = observed error ratio / (1 - SLO) = 0.05 / 0.001 = **50**.
(c) 30 days / 50 = 0.6 days = **14.4 hours**.

Check on (b): 20 minutes at burn 50 is 50 x (20 / 43,200) = 2.3% of the window, which agrees.
</details>

### Drill A5. Alert thresholds

(a) What fraction of a 30-day budget does a burn rate of 14.4 sustained for 1 hour consume? (b) 6x for 6 hours? (c) 1x for 3 days? (d) Why pair the long window with a short confirming window?

<details><summary>Answer</summary>

Fraction = burn x (hours / 720).

(a) 14.4 x 1 / 720 = **2%**. (b) 6 x 6 / 720 = **5%**. (c) 1 x 72 / 720 = **10%**.
(d) A long window alone keeps firing after the problem is fixed, because the average stays high for a long time. The short window (about 1/12 of the long one: 5 min for 1 h) must also exceed the threshold, so the alert resets within minutes of mitigation and does not page for a problem that has already ended.

Tie to A4: the 50x burn there would trip the 14.4x/1 h page within a few minutes (both windows exceed 14.4).
</details>

### Drill A6. N-1 capacity

(a) Three AZs with equal nodes. What maximum average utilization lets you survive the loss of one AZ? (b) A pool of 4 nodes, each capable of 1,000 req/s, has a peak of 4,000 req/s with one node idle on average ("it is N+1"). Is it? (c) You need to carry a 6,000 req/s peak through the loss of one of three AZs, nodes at 1,000 req/s. How many nodes in total, and in each AZ?

<details><summary>Answer</summary>

(a) Utilization u across 3 AZs; after losing one, the survivors carry u x 3/2. Need u x 3/2 <= 1, so u <= **66.7%**.
(b) Four nodes at a 4,000 req/s peak are at 100% with all four up. It is N, not N+1. Losing one leaves 3,000 req/s of capacity for 4,000 req/s: 133% load, and the survivors fail in turn (section 13.1, pattern 1). N+1 needs 5 nodes for that peak.
(c) After losing one AZ, two AZs must hold 6 nodes (6,000 / 1,000) at 100%, so 3 nodes per AZ at the limit, 9 nodes total. At 100% on the survivors you have no headroom; with a 20% safety margin: 6 / 0.8 = 7.5, so 8 nodes across two surviving AZs = 4 per AZ, 12 total. The point is the shape of the calculation: total = peak / (cap x (1 - 1/AZs)), plus margin.
</details>

### Drill A7. Request-based SLI definition

In one minute the service saw 10,000 requests: 9,750 returned 2xx, 200 returned 4xx caused by invalid client input, and 50 returned 5xx or timed out. Of the 9,750 successes, 30 took longer than the 300 ms latency threshold. Compute the SLI with "good = 2xx within 300 ms" and "valid = everything except client errors", and the burn rate for that minute against a 99.9% SLO.

<details><summary>Answer</summary>

Valid = 10,000 - 200 = 9,800 (client errors are not the service's fault, so they leave the denominator).
Good = 9,750 - 30 = 9,720.
SLI = 9,720 / 9,800 = **99.18%**. Error ratio = 80 / 9,800 = 0.82%; burn rate = 0.0082 / 0.001 = **8.2x**.

Note the slow responses count as bad even though they were 2xx: latency is part of "good". Also check that your categories are mutually exclusive (2xx + 4xx + 5xx = total); an SLI pipeline whose categories overlap is wrong before it is slow.
</details>

## B. Timeouts, retries, overload, breakers, bulkheads

### Drill B1. Retry multiplier

(a) Three tiers (client-facing A, B, C) each call the next with 3 total attempts, and C calls the database with 3 attempts. Worst-case attempts at the database for one user request? (b) With a one-retry policy (2 attempts) at 5 tiers? (c) With a 10% retry budget at 3 tiers? (d) Expected attempts per request at failure probability p = 0.5, 3 attempts, single layer; and at p = 0.2.

<details><summary>Answer</summary>

(a) A->B, B->C, C->DB: three hops each with 3 attempts: 3^3 = **27** database attempts. (If the user also retries 3 times: 81.) The README's "m^n" counts hops, so state clearly which hops you count.
(b) 2^5 = **32**.
(c) With each tier limited to 10% extra: 1.1^3 = **1.331** (about 1.33x).
(d) E = (1 - p^k) / (1 - p). p = 0.5: (1 - 0.125) / 0.5 = **1.75**. p = 0.2: (1 - 0.008) / 0.8 = **1.24**. At p = 1 it is k = 3, the worst case, exactly when the dependency is least able to take it.
</details>

### Drill B2. Backoff schedules

Base 100 ms, cap 10 s. (a) Maximum sleep before attempts 2, 3, 4, 5 with decorrelated jitter `min(cap, uniform(base, prev x 3))`, starting with prev = base, assuming the worst random draws. (b) Full jitter `uniform(0, min(cap, base x 2^n))` with n = 0, 1, 2, ...: expected sleep at n = 3, and the first n where the cap binds.

<details><summary>Answer</summary>

(a) Upper bounds: 100 x 3 = 300; 300 x 3 = 900; 900 x 3 = 2,700; 2,700 x 3 = **8,100 ms**. Each range's lower bound is always the base (100 ms). The cap of 10,000 ms does not bind yet.
(b) At n = 3 the upper bound is 100 x 8 = 800 ms, so the mean is **400 ms**. Cap binds when base x 2^n >= 10,000: 2^n >= 100, so n = **7** (12,800 > 10,000).
</details>

### Drill B3. Deadline propagation

Inbound deadline 800 ms. Service A calls B with local cap 500 ms per attempt, reserve 30 ms, up to 3 attempts, and every attempt times out at its limit. Compute each attempt's timeout using `min(local cap, remaining - reserve)`, and how many attempts are made.

<details><summary>Answer</summary>

* Attempt 1: remaining 800; min(500, 800 - 30 = 770) = **500 ms**. Elapsed 500; remaining 300.
* Attempt 2: min(500, 300 - 30 = 270) = **270 ms**. Elapsed 770; remaining 30.
* Attempt 3: remaining 30 - reserve 30 = 0: **do not start**.

Two attempts, then A fails (or falls back) with 30 ms to spare. Without propagation, A would run attempt 3 for another 500 ms and B (and C) would work for a caller that left at 800 ms. Also note attempt 2 only had a chance to succeed if B's healthy latency is under 270 ms.
</details>

### Drill B4. Thread arithmetic and timeouts

A service handles 100 req/s, each needing one blocking call to a dependency. (a) The dependency black-holes SYNs and the client uses the Linux default connect behavior (about 127 s). How many threads are blocked at steady state? (b) With a 2 s total timeout? (c) With a 2 s timeout and a bulkhead of 150 permits for this dependency, and a pool of 500 threads shared with other work, how many threads can the dependency consume at most, and what happens to the rest of the 100 req/s?

<details><summary>Answer</summary>

Little's law: in-flight = arrival rate x time in system.

(a) 100 x 127 = **12,700 threads**. The 500-thread pool is gone in 5 seconds (500 / 100).
(b) 100 x 2 = **200 threads**. Survivable, but still 40% of a 500-thread pool.
(c) At most **150 threads** (the permits). The arrival 100 req/s x 2 s = 200 > 150 would want more, so in steady state about 150 / 2 = 75 req/s of attempts hold permits and about 25 req/s are rejected immediately by the bulkhead. The other 350 threads keep serving requests that do not need the dependency. Damage is limited to the endpoints that need it.
</details>

### Drill B5. Bulkhead sizing

2,000 req/s to a dependency with healthy latency 50 ms. (a) Healthy concurrency? (b) Pick a bulkhead with 1.5x headroom. (c) The dependency degrades to 2 s: concurrency required, throughput the bulkhead permits, and rejected rate. (d) How fast does a shared 500-thread pool die in the same scenario?

<details><summary>Answer</summary>

(a) 2,000 x 0.05 = **100**.
(b) 1.5 x 100 = **150 permits**.
(c) Required: 2,000 x 2 = 4,000. The bulkhead permits 150 / 2 s = **75 req/s** to complete; the remaining 2,000 - 75 = **1,925 req/s** are rejected in microseconds (or fall back). No threads wait for more than the 2 s timeout, and only 150 are ever held.
(d) 500 threads / 2,000 per second = **0.25 s** (a little longer because some requests are in flight at healthy speeds; the order of magnitude is what matters).
</details>

### Drill B6. The backlog arithmetic (metastable failure)

Capacity 1,000 req/s, normal load 900 req/s, clients give up after 1 s. A spike to 1,500 req/s lasts 10 s, then load returns to 900. FIFO queue, no deadline checking. (a) Backlog at the end of the spike. (b) Queue wait for a request arriving just after the spike. (c) Drain rate and time until backlog is empty. (d) For how long are responses useless (wait exceeds 1 s)? (e) What changes if the server drops requests whose deadline expired, at no cost?

<details><summary>Answer</summary>

(a) Net growth = 1,500 - 1,000 = 500 req/s x 10 s = **5,000** requests.
(b) 5,000 / 1,000 = **5 s**, five times the client timeout.
(c) Drain = 1,000 - 900 = **100 req/s**; 5,000 / 100 = **50 s** to empty.
(d) A new arrival waits backlog / 1,000. It is useful once the backlog is under 1,000 (1 s of work). The backlog falls from 5,000 to 1,000 at 100/s in **40 s**. For those 40 s the server is 100% busy producing responses nobody reads: goodput is about 0. If the clients retry on timeout, effective load is above 1,000 and the backlog never drains: the outage is self-sustaining.
(e) Expired requests are discarded without work, so capacity is spent only on requests whose clients still wait. Recovery takes about as long as the client timeout (1 s) after the spike, instead of 40-50 s. See the third row of the model in section 9.2 (93% of work useful, versus 12%).
</details>

### Drill B7. Circuit-breaker parameters

Window of 20 calls, `min_calls` 10, failure ratio 0.5, open for 5 s, 2 probes. (a) A dependency fails 100% of calls fast; each of 30 instances sends 20 req/s. How many failed calls does the fleet absorb before all breakers open? (b) The dependency returns errors for 3 of every 10 calls forever. Does it trip? (c) The dependency answers every call in 4 s but the client timeout is 5 s and the breaker counts only errors. Does it trip, and what is the fix? (d) Why must late results arriving in the Open state be ignored?

<details><summary>Answer</summary>

(a) Each instance needs 10 failed calls to reach `min_calls` with a 100% failure ratio: 30 x 10 = **300 failed calls** across the fleet (each instance opens after 0.5 s at 20 req/s). Local breakers learn independently; that is the price of no coordination.
(b) 30% is under the 50% threshold: **no trip**. That is correct behavior; retries (budgeted) handle a 30% transient error rate, and a breaker that opened here would turn a partial degradation into a full outage.
(c) **No trip**: nothing failed, yet each call holds a thread for 4 s, so in-flight work is 4 s x arrival rate. Fix: count calls slower than a threshold as failures (slow-call rate), and tighten the timeout toward healthy p99.9.
(d) They describe requests sent before the trip. Counting them would either mutate the window that has just been reset or, in Half-Open, flip the state based on stale evidence.
</details>

### Drill B8. Cache stampede

A hot key serves 10,000 req/s; a miss costs 50 ms of database time. The key expires. (a) How many requests hit the database with no coalescing? (b) With single-flight? (c) With a 300 s TTL and +/-20% jitter, over what interval do expirations spread for a fleet of keys all loaded at the same moment?

<details><summary>Answer</summary>

(a) During the 50 ms refill, 10,000 x 0.05 = **500** requests miss concurrently, and 500 simultaneous queries may exceed the DB connection limit (default Postgres `max_connections` is 100), which turns a miss into an outage.
(b) **1** (one loader; the other 499 wait on its result or serve stale).
(c) TTL ranges from 240 s to 360 s: a **120 s** spread instead of a single instant.

Other mitigations: probabilistic early refresh, stale-while-revalidate, pre-warming.
</details>

## C. Health, gray failure, redundancy, isolation

### Drill C1. Detection delay

Four backends share 2,000 req/s evenly. The LB probes every 5 s and marks a node unhealthy after 3 consecutive failures. One backend crashes between probes. (a) Range of time until ejection. (b) Requests routed to the dead node during that window. (c) Survivors' load after ejection, and whether a pool normally at 80% utilization survives.

<details><summary>Answer</summary>

(a) The first failed probe comes 0-5 s after the crash, then two more at 5 s intervals: **10-15 s**.
(b) The dead node gets 2,000 / 4 = 500 req/s: 500 x 10 = **5,000** to 500 x 15 = **7,500** requests fail (unless retried onto another node, which needs idempotency and a budget).
(c) 2,000 / 3 = 667 req/s per survivor, up from 500: +33%. At 80% utilization (800 req/s each at 1,000 capacity): the share to carry is 800 x 4/3 = **1,067 req/s > 1,000**. The pool is overloaded and will cascade. Peak utilization for N+1 with N = 4 must be at most 75%.
</details>

### Drill C2. Gray failure and per-request odds

A network interface drops 2% of connections; the health check passes. A user request makes 5 sequential calls through it. (a) Probability a request fails with no retries. (b) With up to 3 attempts per call, independent. (c) What does an active health probe do, and what would catch this?

<details><summary>Answer</summary>

(a) 1 - 0.98^5 = **9.6%**: five calls turn "2%" into nearly 10%.
(b) Per-call failure after 3 attempts = 0.02^3 = 8 x 10^-6; for five calls about 4 x 10^-5 (0.004%). Retries are the right tool *for this fault*, if the calls are idempotent and budgeted (and the retry budget is not already spent).
(c) A probe sees 98% success per probe: three consecutive failures have probability 0.02^3 = 8 x 10^-6 per window, so the node stays "healthy". Caller-side outlier detection (passive: ejection on observed error rate over a window) catches it, with a cap on ejection percentage. This is differential observability (section 4, gray failure).
</details>

### Drill C3. Which health check, which action

For each failing check, name the correct consequence and the bug in the design: (1) Liveness probe calls the database; the database has a 20 s blip. (2) Readiness probe calls the shared cache; the cache is down for all 30 pods. (3) A node's `/health` is served by a dedicated thread while its worker pool is wedged.

<details><summary>Answer</summary>

1. All 30 pods fail liveness and are restarted: a 20 s blip becomes a full restart plus cold caches and a reconnect storm. Liveness must check only the process itself.
2. Every pod is removed from the load balancer: zero healthy backends even though pods could serve cache-miss traffic from the database. Fixes: do not gate readiness on a soft dependency, and make the LB fail open (panic threshold: route to all when fewer than 50% are healthy).
3. Gray failure: the node is "healthy" and useless. The probe must exercise the worker path (a shallow request through the same queue), and callers need outlier detection on latency and errors.
</details>

### Drill C4. Shuffle sharding

N = 10 workers, each customer is assigned k = 3 workers by hash. (a) Number of distinct assignments. (b) Fraction of other customers sharing all three workers with one poison customer. (c) Fraction sharing at least one. (d) Compare to 5 static shards of 2 workers.

<details><summary>Answer</summary>

(a) C(10,3) = **120**.
(b) 1/120 = **0.83%**.
(c) 1 - C(7,3)/C(10,3) = 1 - 35/120 = **70.8%** share at least one worker. These customers are degraded, not down, provided clients fail over across their three workers.
(d) With 5 shards of 2, a poison customer takes out its shard: 1/5 = **20%** of customers fully affected. Shuffle sharding cuts that to 0.83% at the same worker count, at the cost of client-side failover logic and per-worker breakers. It does not help against a bug triggered by every customer's input, or against load above the total capacity.
</details>

### Drill C5. Hedging and tail fan-out

A request fans out to 20 backends in parallel; each call has p99 = 400 ms. (a) Probability that a user request sees at least one call slower than 400 ms. (b) Same for fan-out 100. (c) Hedging at the per-call p95 adds how much load, and when should hedging be disabled?

<details><summary>Answer</summary>

(a) 1 - 0.99^20 = **18.2%**. (b) 1 - 0.99^100 = **63.4%**.
(c) About **5%** extra requests (those slower than p95 get a second copy). Disable it when the backend reports saturation or under a retry budget exhaustion, because under overload a hedge is a retry (and the whole fleet would add ~5% or more when it hurts most).
</details>

### Drill C6. Redraw from memory

Without looking, redraw (1) the breaker state machine with the transition conditions, and (2) the layered defence flowchart for one call. Then compare with sections 7 and 18.

<details><summary>Answer</summary>

Checklist for (1): three states; Closed -> Open on failure ratio >= threshold over at least `min_calls`; Open -> Half-Open after the open duration; Half-Open -> Closed after N probe successes; Half-Open -> Open on any probe failure; window reset on closing.

```mermaid
stateDiagram-v2
  [*] --> Closed
  Closed --> Open: ratio >= threshold and calls >= min_calls
  Open --> HalfOpen: open duration elapsed
  HalfOpen --> Closed: N probes succeed
  HalfOpen --> Open: any probe fails
```

Checklist for (2): deadline check first, then admission (concurrency or queue delay), then breaker, then bulkhead, then the call with `min(local, remaining - reserve)`, retry loop only for idempotent and transient errors within budget, and a fallback for every reject branch. If your drawing has retries at every layer or a breaker after the bulkhead with no fallback, redo it.
</details>

## D. Idempotency, DR, chaos, postmortems

### Drill D1. Idempotency timeline

A client sends `POST /payments` with `Idempotency-Key: K1`. The server commits the payment and the response is lost. The client retries. (a) What does the server do on the retry? (b) The client mistakenly sends K1 with a different amount. (c) The server crashes after charging the payment provider but before marking the key `done`. How is a duplicate charge avoided?

<details><summary>Answer</summary>

(a) The insert into the idempotency table conflicts on the key; the fingerprint matches; state is `done`, so return the **stored response** with the same status code. If state is `in_progress` (concurrent retry), return 409 or a "processing" response, never run the effect twice.
(b) Same key, different fingerprint: reject with 422 (or 409); it is a client bug and silently honoring either request is wrong.
(c) The local transaction cannot roll back an external effect. Pass the same idempotency key (or a stable derived id) to the provider so it dedupes; or write an outbox row in the same transaction as the business write and let a relay deliver with a stable message id. Without one of these, the retry after the crash charges twice.
</details>

### Drill D2. Choosing a DR tier

Pick the cheapest tier from backup/restore, pilot light, warm standby and active-active, and justify: (a) RPO 24 h, RTO 24 h, internal reporting tool. (b) RPO 5 min, RTO 2 h, B2B SaaS. (c) RPO 1 min, RTO 10 min. (d) RPO near 0, RTO under 1 min, payments authorization.

<details><summary>Answer</summary>

(a) **Backup and restore**: nightly backups to another region cover both objectives.
(b) **Pilot light**: data replicated continuously (RPO 5 min is met by WAL shipping or async replication), compute scaled up on demand within 2 h. Test the scale-up and quota.
(c) **Warm standby**: a scaled-down live stack; promoting and scaling it takes minutes. Pilot light's tens of minutes to hours would miss a 10-minute RTO.
(d) **Active-active**, with an explicit data design (single home region per account, or a globally consistent store) and with the caveat that it does not defend against a bad deploy that ships to both regions, so staged rollout and PITR are still required.

Always ask for the cost of downtime first; picking a tier without it is the interview trap in section 21.
</details>

### Drill D3. RTO from restore throughput

A database holds 2 TB (2,000,000 MB). (a) Restore time at 200 MB/s and at 50 MB/s, before WAL replay. (b) A 500 GB database at 200 MB/s. (c) With archive_timeout of 300 s, what is the worst-case RPO from the WAL archive?

<details><summary>Answer</summary>

(a) 2,000,000 / 200 = 10,000 s = **2.78 h**; at 50 MB/s: 40,000 s = **11.1 h**.
(b) 500,000 / 200 = 2,500 s = **41.7 min**, plus WAL replay, index and cache warm-up, validation, and cutover. Plan the RTO at the lab figure multiplied by 1.5-2 and verify it with a restore drill (Lab 7).
(c) Up to **300 s** (5 min) of committed transactions may sit in a WAL segment that was not yet archived. Reduce with streaming replication or a shorter `archive_timeout` at the cost of more small segments.
</details>

### Drill D4. Failover and replication lag

An async primary-replica pair carries 500 committed transactions/s. Replication lag is 200 ms when the primary dies and the replica is promoted. (a) Transactions lost. (b) What must be in place so the old primary does not accept writes if it comes back? (c) Why does a backup not protect you from `DELETE FROM orders` run without a `WHERE`, but PITR does?

<details><summary>Answer</summary>

(a) 500 x 0.2 = **about 100** transactions (this is the RPO in transactions; measure the real value with `sdm util checksum` as in the labs).
(b) **Fencing**: a lease or epoch number, or STONITH, so the old primary is demoted or isolated. Otherwise two primaries accept writes (split brain).
(c) Replication faithfully replicates the delete to the replica within milliseconds. A periodic snapshot taken before the delete preserves old data, but loses everything since. Base backup plus WAL archive lets you replay up to a timestamp or LSN just before the mistake (point-in-time recovery).
</details>

### Drill D5. Write a chaos hypothesis

Product page calls a recommendation service, which sometimes gets slow. Write a complete experiment using the template (hypothesis, steady-state metric, injection, blast radius and abort, prediction).

<details><summary>Answer</summary>

One acceptable answer; yours needs the same fields, with numbers and an abort condition.

* **Hypothesis:** when the recommendation service adds 3 s of latency, `/product/{id}` still returns 200 with default recommendations for at least 99.9% of requests and p99 stays under 400 ms.
* **Steady state:** success ratio and p99 at the `sdm load http` client at 200 req/s for 5 minutes before injection (control).
* **Injection:** `sdm proxy` in front of the recommendation service with `latency_ms` 3000, for 120 s, then `DELETE /faults`.
* **Blast radius and abort:** local Compose; abort if the client error ratio exceeds 5% for 20 s.
* **Prediction:** breaker opens within 10 s (needs min_calls failures or slow calls); error ratio under 1% after 15 s; recovery within 30 s of fault removal. During the first seconds, p99 may rise to the per-attempt timeout.
* **Verdict:** record observed values; a refuted prediction (for example, breaker never opened because it counted only errors, not slow calls) becomes a ticket with an owner and a date.
</details>

### Drill D6. Critique a postmortem

A postmortem says: "Root cause: engineer deployed a bad config to all regions at once. Action items: be more careful; add a second reviewer." Rewrite the analysis as contributing factors with measurable actions.

<details><summary>Answer</summary>

Contributing factors (each necessary, none sufficient): (1) config deployed to 100% in one step (no staged rollout); (2) no validation of the config against the previous version or a canary; (3) alerts fired 14 minutes after impact (no SLO burn-rate alert; time to detect 14 min); (4) rollback required a manual multi-step process (time to mitigate 41 min); (5) the dashboard used for diagnosis depended on the same config system.

Actions, each with owner, date and measurable outcome: config pushes go through waves (1%, 10%, 100%) with automatic abort on SLI regression (verified by a game day that injects a bad config and expects abort within 5 minutes); burn-rate alert 14.4x/1 h and 6x/6 h in place (verified by replaying the incident's error series); one-command rollback with a tested time under 5 minutes. "Be more careful" removes no class of failure and is not an action item.
</details>
