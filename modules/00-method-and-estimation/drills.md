# Module 00 drills: estimation, reasoning, diagrams, failure walkthroughs

Twenty drills. Do each on paper first, with units on every line, **then** open the answer. Time-box: 5-10 minutes
for arithmetic drills, 10-15 for walkthroughs and diagrams. Round to 2-3 significant figures; a result within 10% of the
worked answer is a pass for estimation drills (assumptions may differ, so check your own arithmetic, not only the final number).
The numbers were recomputed with a small program (section "Check your arithmetic" at the end).

Constants used: 86,400 s/day; 2.592M s per 30-day month; 3.156e7 s/year (365.25 days = 8,766 h); 1 Gbps = 125 MB/s raw and
about 110 MB/s usable; decimal units (KB = 1,000 B) unless stated.

| # | Type | Topic |
|---|---|---|
| 1 | Requirements | Turn five vague asks into NFR rows |
| 2 | Estimation | Requests per day to QPS, peak |
| 3 | Estimation | Event storage with replication, compression, headroom |
| 4 | Estimation | Bandwidth, bits versus bytes |
| 5 | Reasoning | Little's law and a connection pool |
| 6 | Reasoning | M/M/1 mean and p99 |
| 7 | Reasoning | Availability in series, and what a fallback buys |
| 8 | Reasoning | Error budget, burn rate, which alert fires |
| 9 | Reasoning | Fan-out tail |
| 10 | Estimation | Servers, headroom, losing an availability zone |
| 11 | Estimation | Cache memory sizing |
| 12 | Estimation | Chat: storage and connections |
| 13 | Estimation | Feed fan-out on write: the celebrity |
| 14 | Estimation | A units trap |
| 15 | Reasoning | A latency budget that cannot be met |
| 16 | Failure walkthrough | Cache restart and the cold-start storm |
| 17 | Failure walkthrough | Retry amplification |
| 18 | Failure walkthrough | A slow dependency exhausts a thread pool |
| 19 | Diagram from memory | The design loop and one request path |
| 20 | Failure walkthrough | Primary failover during peak |

---

## Drill 1: Quantify the vague asks

Rewrite each ask as one or more NFR rows of the form "attribute, target, how measured". State at least one clarifying
question you would ask, and one assumption you would label if you could not ask.

1. "The site must be fast."
2. "It has to be highly available."
3. "Users should never lose their data."
4. "It must scale to millions of users."
5. "Search results should be up to date."

<details><summary>Answer</summary>

| Ask | Clarifying question | NFR rows |
|---|---|---|
| 1. Fast | Which operations? Measured where? What percentile? Which clients (mobile on a 100 ms RTT, or in-region)? | Product page: server-side p99 under 200 ms and p50 under 60 ms, measured at the load balancer, at the design peak of 4,600 requests/s. Checkout: p99 under 800 ms. |
| 2. Highly available | Which operations are critical? What counts as down (5xx, timeouts, slow responses)? Over what window? Planned maintenance included? | Checkout: 99.95% of requests succeed (status below 500, under 2 s) per rolling 30 days, measured at the load balancer: error budget 21.6 minutes of full outage or 0.05% of requests. Browsing: 99.9% (43.2 minutes). |
| 3. Never lose data | Which data? What failure (disk, node, zone, operator error, bug)? Acceptable loss for each class? | Orders and payments: RPO 0 for acknowledged writes under single-node and single-zone failure (synchronous replication to a second zone before acknowledging); daily point-in-time backup with 5-minute RPO against operator error; restore tested quarterly. Clickstream: up to 60 s of loss accepted. |
| 4. Scale to millions | Registered or daily active? Growth rate? Peak concurrency? What must not require redesign? | 5M DAU at launch, 10x within 18 months; design for 5,000 peak requests/s with a documented path to 50,000 without schema change (user_id kept in every table). |
| 5. Up to date | Which data (catalog, availability, price)? What does stale cost (wrong price versus missing item)? | Search index reflects a catalog change within 60 s at p99 (freshness SLI = fraction of changes visible within 60 s, target 99%); prices at checkout are read from the primary and always current. |

If you could not ask, assumptions to label: A1 DAU = 20% of registered, A2 peak factor 3, A3 write acknowledgement means
durably committed, A4 the SLO window is 30 days. The point: every row has a number, a percentile or window, and a measurement point.
</details>

---

## Drill 2: Requests per day to QPS

A product serves 250 million requests per day. Peak factor 3. (a) Average QPS? (b) Peak QPS? (c) With a 100 ms mean
service time and a peak of N in flight, how many requests are in flight at peak (Little's law)?

<details><summary>Answer</summary>

(a) 250,000,000 / 86,400 = **2,894 requests/s** (shortcut: 100M/day is 1,160/s, so 250M is 2,900).
(b) 2,894 x 3 = **8,681/s**, call it 8,700.
(c) L = lambda x W = 8,681 x 0.1 = **868 requests in flight** on average at peak. A pool or thread count of a few hundred
per fleet is needed; a single process with 64 workers cannot hold this alone.
</details>

---

## Drill 3: Event storage

300 million events per day, 120 bytes each, retained 90 days, replication x3, compression 5x on disk, disks must stay under
60% full. (a) Raw data? (b) Replicated, uncompressed? (c) Replicated and compressed? (d) Disk to provision?

<details><summary>Answer</summary>

(a) 300e6 x 120 B = 36 GB/day; x 90 = **3.24 TB**.
(b) x 3 = **9.72 TB**.
(c) 9.72 / 5 = **1.94 TB** physical.
(d) 1.94 / 0.6 = **3.24 TB** provisioned. Coincidentally equal to (a); do not let that fool you.
Sanity: average ingest is 300e6/86,400 = 3,472 events/s = 417 KB/s, trivial. This is a storage problem, not a throughput problem.
Check against the plausible-error list: forgetting replication would underprovision by 3x; forgetting free space by 1.7x; assuming
5x compression for row-store data when 1.5-3x is typical would underprovision by up to 3x, which is why you measure compression on sample data.
</details>

---

## Drill 4: Bandwidth and bits versus bytes

(a) A service returns 30 KB thumbnails at 2,000 requests/s. What egress bandwidth is that, in MB/s and in Mbit/s, and what share of a 1 Gbps link?
(b) How long to copy a 4 TB dataset over a 1 Gbps link at raw line rate, and at a realistic 110 MB/s?

<details><summary>Answer</summary>

(a) 2,000 x 30 KB = 60,000 KB/s = **60 MB/s = 480 Mbit/s**. Against raw 125 MB/s that is 48%; against usable 110 MB/s it is 55%.
Little headroom: at 3x peak this link saturates, so thumbnails need a CDN or a 10 Gbps path.
(b) 4e12 B / 125e6 B/s = **32,000 s = 8.9 h** raw; at 110 MB/s: 36,364 s = **10.1 h**. Add protocol retries and contention: plan 12 h or ship a disk.
</details>

---

## Drill 5: Little's law and a connection pool

An API handles 3,000 requests/s with a mean latency of 40 ms; each request holds one database connection for its whole duration.
(a) Mean connections in use? (b) If the pool holds 100, what is the maximum sustainable throughput? (c) What pool size would you set
and why not exactly (a)?

<details><summary>Answer</summary>

(a) L = 3,000 x 0.040 = **120 connections** in use on average.
(b) With a pool of 100: 100 / 0.040 = **2,500 requests/s** maximum. At 3,000/s requests queue for connections, latency
grows, and L never settles (the system is unstable at that offered rate).
(c) 120 is the mean; variance and bursts need 1.5-2x: **180-240** across the fleet. But the database also has a limit (each
PostgreSQL connection costs memory and a backend process; hundreds of active connections hurt throughput), so for a large fleet the real answer is a
pooler such as pgbouncer plus keeping the mean latency down. Sizing = concurrency demand (Little) versus what the database can run concurrently.
</details>

---

## Drill 6: M/M/1 mean and p99

A single server has mean service time 2 ms (mu = 500/s). Requests arrive at (a) 450/s and (b) 475/s. Give mean time in system and p99, and the
multiple of service time in each case.

<details><summary>Answer</summary>

W = 1 / (mu - lambda); sojourn time is exponential with rate (mu - lambda), so p99 = ln(100) x W = 4.605 W.

(a) rho = 0.9. W = 1/50 = **20 ms** (10x the service time). p99 = **92.1 ms**.
(b) rho = 0.95. W = 1/25 = **40 ms** (20x). p99 = **184.2 ms**.
A 5-point increase in utilization doubled latency. Real services with variable service time or bursty arrivals are worse;
a multi-server pool at the same utilization is better. This is why you plan for 50-70% at peak.
</details>

---

## Drill 7: Availability in series

A request path needs three independent hard dependencies: 99.95%, 99.9% and 99.99%. (a) Composite availability and downtime per year?
(b) If the 99.9% one can be made optional (the page renders without it), what changes? (c) Name one reason the real number is worse than (a).

<details><summary>Answer</summary>

(a) 0.9995 x 0.999 x 0.9999 = **0.99840** (99.84%). Downtime = 0.0016 x 8,766 h = **14.0 hours/year** (about 70 minutes a month), worse than the worst dependency alone.
(b) Without it on the critical path: 0.9995 x 0.9999 = 0.99940, **5.26 h/year**: a 2.7x reduction, bought by a fallback rather
than by a better component. Degraded modes beat extra nines.
(c) Failures are correlated (shared deploy pipeline, shared network, shared config push), and the arithmetic assumes
independence; also each hop adds its own failure modes (timeouts, retries, deploys) that are not in the vendors' numbers.
</details>

---

## Drill 8: Error budget and burn rate

SLO: 99.95% of requests succeed over 30 days. For the last hour the error ratio has been 0.5%. (a) Error budget in minutes of full
outage? (b) Burn rate? (c) If it continues, when is the whole budget gone? (d) Which of these alert rules fires: page at 14.4x
over 1 h; page at 6x over 6 h; ticket at 1x over 3 days? (e) How much budget does 6 hours at this rate consume?

<details><summary>Answer</summary>

(a) 0.0005 x 30 x 1,440 min = **21.6 minutes**.
(b) 0.005 / 0.0005 = **10x**.
(c) 720 h / 10 = **72 hours** from the start of the burn if it were the only error source (the budget was assumed full).
(d) 14.4x over 1 h: **does not fire** (10 < 14.4). 6x over 6 h: **fires once the 10x burn has lasted 6 hours** (and the paired short window still shows
it). 1x over 3 days: would also fire. If the incident is a total outage the 14.4x rule catches it in minutes; a steady 10x leak is caught by the slower rule, which is exactly why there are several.
(e) 10 x 6 h / 720 h = **8.3%** of the monthly budget (the 6x/6 h rule is calibrated to 5%: 6 x 6/720).
</details>

---

## Drill 9: Fan-out tail

A search request queries 50 shards in parallel and waits for all. Each shard exceeds its own p99 latency 1% of the time (independently).
(a) What fraction of user requests see at least one slow shard? (b) For this fan-out to hit a slow shard at most 1% of the time, how rare must slow responses be per shard?
(c) Name two mitigations that do not reduce fan-out, and the price of each.

<details><summary>Answer</summary>

(a) 1 - 0.99^50 = **39.5%**. The "p99" of a shard is the typical experience of the fan-out request.
(b) (1-p)^50 >= 0.99 gives p <= 1 - 0.99^(1/50) = **0.0201%**, so each shard must be slow no more than about 1 time in 5,000
(its p99.98 must be inside the target).
(c) Hedged requests (send a duplicate to another replica after about the p95 delay): about 5% extra load, needs replicas and idempotent reads. Deadlines with partial results
(drop shards that miss a time limit): lowers completeness, needs the product to accept it. Others: caching, tied requests (cancel the loser), or backup replicas.
Correlated slowness (shared GC pause, shared disk, noisy neighbor) makes the true number worse than the formula.
</details>

---

## Drill 10: Servers, headroom, zone loss

Peak load is 12,000 requests/s. One node sustains at most 2,000 requests/s (measured on your schema), and you plan for 60% utilization at peak.
(a) Nodes needed for normal operation? (b) You run in 3 zones and must survive the loss of a zone while still at 60% on the
survivors. How many nodes in total, and what is the steady-state utilization? (c) Repeat for 2 zones.

<details><summary>Answer</summary>

(a) Usable per node 2,000 x 0.6 = 1,200; 12,000 / 1,200 = **10 nodes**.
(b) After losing one of 3 zones, 2 zones must hold 10 nodes: 5 per zone, so **15 nodes** total (5 per zone). Steady state: 12,000 / (15 x 2,000) = **40%**
utilization; after the loss: 12,000 / (10 x 2,000) = 60%.
(c) With 2 zones the surviving zone must hold all 10: **20 nodes**, steady-state 30%. The cost of N+1 across few zones is high; that is
why 3 zones is the common minimum for a "survive a zone" requirement (overhead 50% versus 100%).
Note: the 2,000 rps figure is the dominant assumption; a 2x error moves the answer from 15 to 8 or 30. Measure it (lab 5, project A5).
</details>

---

## Drill 11: Cache memory

You want to cache the hot set of a catalog: 50 million objects of 400 bytes, with 80 bytes of per-entry overhead in the cache. Keep 20% of memory free for fragmentation and spikes. (a) Memory required? (b) If the hit ratio is 90% and peak reads are 30,000/s, how many reads reach the database, and with a cold cache?

<details><summary>Answer</summary>

(a) 50e6 x (400 + 80) = 24 GB of data; with 20% free: 24 / 0.8 = **30 GB**. Two 16 GB nodes would not do it with replication; plan 3-4 nodes of 16 GB or 2 of 32 GB (and a decision on whether a replica is needed or a warm-up plan is cheaper).
(b) Warm: 30,000 x 0.1 = **3,000 reads/s**. Cold: **30,000 reads/s** (10x). The database must survive the cold case or the restart procedure must warm it
(see drill 16). The hit ratio itself should be predicted from a skew model and checked with `sdm sim cache`, not assumed.
</details>

---

## Drill 12: Chat storage and connections

20M daily active users send 40 messages/day each, 200 bytes per message including metadata, kept 1 year, replicated x3. At the evening peak 25% of DAU hold a connection, each costing about 50 KB of server memory.
(a) Messages/s on average and at peak (factor 3)? (b) Storage per day, per year, replicated? (c) Memory for connections?

<details><summary>Answer</summary>

(a) 20e6 x 40 = 800M messages/day; /86,400 = **9,259/s** average; **27,800/s** at peak.
(b) 800M x 200 B = **160 GB/day**; x 365 = **58.4 TB/year**; x3 = **175 TB**. Add 1.5x for indexes and slack: about 260 TB.
(c) 5M connections x 50 KB = **250 GB** of RAM, so at, say, 100k connections per 16 GB gateway node (5 GB for connections) you would need at least 50
gateway nodes plus headroom. Conclusion: chat is dominated by storage growth and connection fan-out, not message write rate (27.8k/s is modest when partitioned by room).
</details>

---

## Drill 13: The celebrity

On a feed with fan-out on write, a post by an account with 50 million followers is made. The fan-out workers can insert 100,000 feed entries/s in total. (a) How long
until the last follower has it? (b) Regular traffic already uses 116,000 inserts/s of a 350,000/s cluster; how long with only the spare capacity?
(c) What design does this suggest?

<details><summary>Answer</summary>

(a) 50e6 / 100e3 = **500 s** (8.3 minutes), during which other posts' fan-out queues behind it.
(b) Spare = 350k - 116k = 234k/s: 50e6 / 234e3 = **214 s** (3.6 minutes), and all other users' feed freshness degrades during that time (head-of-line blocking).
(c) A hybrid: push for ordinary accounts, and mark accounts above a follower threshold as pull (merge their recent posts at read time). The threshold
comes from the arithmetic: pick it so that a worst-case push finishes within the freshness SLO (for a 10 s SLO at 100k inserts/s, about 1M followers).
</details>

---

## Drill 14: A units trap

A nightly backup of 100 GB must complete within a 20-minute window over a dedicated 1 Gbps link. (a) Does it fit at line rate? (b) At 110 MB/s usable? (c) What if someone computes "100 GB over 1 Gbps" as 100 seconds?

<details><summary>Answer</summary>

(a) 100e9 B x 8 = 800e9 bits; / 1e9 bit/s = **800 s = 13.3 min**: fits.
(b) 100e9 / 110e6 = **909 s = 15.2 min**: fits with 4.8 minutes (24%) to spare. Any retransmit storm, compression CPU limit, or competing traffic can eat that.
(c) 100 seconds is the **8x** slip: bits mistaken for bytes. The error makes the window look comfortable (17%) when it is 76% used. Write units on every line:
GB x 8 bit/B / (Gbit/s).
</details>

---

## Drill 15: A latency budget that cannot be met

Your target is p99 under 200 ms end to end. Users are 80 ms RTT from your region. (a) Minimum time before the first byte of the response on a cold
HTTPS connection with TCP + TLS 1.3, with zero server time? (b) With TLS 1.2? (c) With keep-alive (warm connection)? (d) What can you do?

<details><summary>Answer</summary>

(a) TCP handshake 1 RTT + TLS 1.3 handshake 1 RTT + request/response 1 RTT = 3 x 80 = **240 ms**, over the 200 ms target before any server work.
(b) TLS 1.2 adds one more round trip: 4 x 80 = **320 ms**.
(c) Warm: 1 RTT = **80 ms**, leaving 120 ms for everything you control (and less after p99 effects).
(d) Reuse connections (keep-alive, HTTP/2, connection pooling in clients), terminate TLS at an edge near the user (at 15 ms RTT to the edge a cold connection is
45 ms; the edge keeps warm connections to your region), use session resumption/0-RTT for repeat visitors, or redefine the SLO to start after connection setup
and state that. Speed of light does not negotiate: 80 ms RTT is physics plus routing.
</details>

---

## Drill 16: Cache restart and the cold-start storm

Design: peak 11,600 reads/s; cache hit ratio 95% in steady state; the database sustains 3,000 reads/s. All cache nodes restart (a deploy bug, or a memory eviction event).
Walk through what happens, compute the numbers, and list mitigations.

<details><summary>Answer</summary>

* Steady state: database sees 11,600 x 0.05 = **580 reads/s** (19% of capacity).
* At restart the cache is empty: the database is offered **11,600/s, 3.9x its capacity**. The queue explodes, latencies climb through the hockey stick, timeouts trigger retries (drill 17), and the load rises further: a metastable failure. The database is now
  unhealthy even if the cache has refilled, because the retry load keeps it saturated.
* To stay under capacity the hit ratio must be at least 1 - 3,000/11,600 = **74.1%** during warm-up, which a Zipf-skewed workload reaches only after the hottest keys are loaded (minutes).
Mitigations, in order of leverage: (1) never restart all cache nodes at once (rolling restarts, replicas); (2) request coalescing so one miss per key goes to the database ("single flight"); (3)
admission control and load shedding in front of the database, so excess requests fail fast with 503 instead of queueing; (4) warm the cache from a snapshot or a replica before taking
traffic; (5) bounded retries with jitter and a retry budget; (6) staggered TTLs to avoid synchronized expirations; (7) size the database for the cold case if cheap, or accept degraded mode and say so in the SLO.
Detection: database queue depth and p99 alerts, cache hit-ratio drop alert, rejected-request rate.
</details>

---

## Drill 17: Retry amplification

A request passes through three layers (gateway, service, database client). Each layer retries a failed call up to 2 more times (3 attempts total). The database
becomes unavailable. (a) How many database attempts does one user request cause? (b) If each layer limits retries to 10% of its first-attempt traffic (a retry budget), what is the worst-case amplification?
(c) What else belongs in a sound retry policy?

<details><summary>Answer</summary>

(a) 3 x 3 x 3 = **27 attempts** per user request at the bottom layer. A system at 1,000 requests/s offers 27,000/s to a dead or struggling database, which makes recovery impossible.
(b) With a 10% budget per layer, each layer multiplies load by at most 1.1: 1.1^3 = **1.33x** worst case.
(c) Timeouts shorter than the caller's deadline; exponential backoff with jitter; retry only idempotent operations (or with idempotency keys); retry at one layer, not all;
circuit breakers to stop calling a failing dependency; propagate deadlines so downstream stops work the caller abandoned; and shed load when overloaded.
</details>

---

## Drill 18: A slow dependency

A service has 200 worker threads and offered load 3,000 requests/s. Each request makes one call to a dependency that normally takes 20 ms and
then has a failure where it takes 2 s (no timeout configured). (a) Normal thread demand? (b) What throughput during the failure? (c) With a 200 ms timeout? (d) Design a fix.

<details><summary>Answer</summary>

(a) L = 3,000 x 0.02 = **60 threads** (30% of the pool).
(b) Each thread is held 2 s: max throughput = 200 / 2 = **100 requests/s**; 97% of the traffic cannot be served. The service looks "down" even though
only its dependency is slow; requests that do not touch the dependency fail too, because no thread is free.
(c) With a 200 ms timeout: 200 / 0.2 = **1,000 requests/s**: still 3x short. Timeouts limit the damage but do not fix capacity.
(d) Bulkheads (a separate bounded pool for that dependency so other endpoints survive), a circuit breaker (after N failures fail fast, which restores throughput to the
non-dependency portion), a fallback (serve stale or degrade), concurrency limits with 503 shedding, and async I/O so a stalled call does not hold a thread. Detect via in-flight gauge, pool-queue depth, dependency latency p99.
</details>

---

## Drill 19: Draw from memory

Without looking, draw (a) the nine-step design loop with the three feedback arrows, and (b) one read request path (client to database) with a latency
budget per hop that sums to a p99 target of 200 ms for a client 40 ms away.

<details><summary>Answer</summary>

(a) Steps: 1 Clarify (functional, non-functional, scale, constraints) -> 2 Estimate -> 3 API and entities -> 4 Data model and access patterns -> 5 High-level design -> 6 Deep dives on
the hardest 1-3 parts -> 7 Failure analysis -> 8 Trade-offs recorded -> 9 Evolution (what changes at 10x, with a trigger). Feedback arrows: failure analysis back to requirements
("we need a degraded mode"), deep dives back to estimation ("the numbers were wrong"), high-level design back to API ("the API is awkward").

```mermaid
flowchart TD
    A[1 Clarify] --> B[2 Estimate] --> C[3 API + entities] --> D[4 Data model + access patterns] --> E[5 High-level design]
    E --> F[6 Deep dives] --> G[7 Failure analysis] --> H[8 Trade-offs] --> I[9 Evolution]
    G -. new requirement .-> A
    F -. numbers wrong .-> B
    E -. API awkward .-> C
```

(b) One acceptable budget (ms; yours may differ if it sums and cites your numbers): client to edge, warm connection, 1 RTT = 40; edge to load balancer 1; load balancer 1; app
server routing, auth and serialization 10; cache lookup 1 (miss); database indexed read 5; response render 5. Sum for a miss = 40 + 1 + 1 + 10 + 1 + 5 + 5 = 63 ms of typical path, leaving 137 ms of
slack that you allocate to queueing (at 70% utilization the p99 multiple is about 15x service time, drill 6), retries, and GC. The lesson is the budget exists, sums, and is checked against the
SLO; a cold connection (3 x 40 = 120 ms) would eat most of it.

```mermaid
sequenceDiagram
    participant C as Client
    participant E as Edge
    participant A as App
    participant K as Cache
    participant D as Database
    C->>E: request (40 ms RTT, warm)
    E->>A: forward (1-2 ms)
    A->>K: GET (about 1 ms)
    K-->>A: miss
    A->>D: indexed read (about 5 ms)
    D-->>A: row
    A-->>C: response (render 5 ms)
```
</details>

---

## Drill 20: Primary failover at peak

A URL shortener runs one PostgreSQL primary and two replicas. Peak write rate is 116 creates/s; a failover (promote a replica) takes 45 s. The redirect path reads from a cache
(95% hit) with replicas behind it. (a) How many create requests fail with no mitigation? (b) What happens to redirects? (c) What fraction of the monthly error budget does the outage use if
the creation SLO is 99.9% and every create fails for 45 s (compare in time, then in requests assuming 38.6 creates/s average)? (d) Mitigations?

<details><summary>Answer</summary>

(a) 116 x 45 = **5,220 failed creates** at peak rate (1,737 at the 38.6/s average).
(b) Redirects keep working: 95% are served from cache, and the 5% misses are read from replicas, which remain readable (a replica being promoted briefly stops serving). Assuming the cache TTL exceeds 45 s,
the user impact on reads is near zero; the failure is confined to writes. Stale cache entries are acceptable for links that do not change.
(c) Time view: 45 s / 2,592 s (43.2 min budget) = **1.74%** of the monthly budget. Request view at average rate: month = 38.6 x 2.592M = 100M creates; budget 0.1% = 100,000 failed creates; 1,737 failed = **1.7%**. Consistent, because the
budget is a ratio. The two views disagree only if the outage lands on peak (5,220 / 100,000 = 5.2%).
(d) Client retries with idempotency keys and backoff (a user sees a delayed success, not an error); a queue or local buffer for creates during failover (bounded, with a clear durability statement); automatic failover
with a fencing mechanism to prevent two primaries; connection pool re-resolution (clients must find the new primary: a common source of extra minutes); rehearse the failover and record the real time in a game day instead of trusting 45 s.
</details>

---

## Check your arithmetic

Verified with `rustc --edition 2024 -O`. It recomputes the headline numbers of drills 2, 3, 5-12, 14, 16, 17 and 20; run it after
you finish the paper work, not before. Changing an assumption and re-running is the intended use.

```rust
//! Recompute the headline numbers of the drills.
fn mm1_w_ms(mu: f64, lambda: f64) -> f64 {
    1000.0 / (mu - lambda)
}

fn series(parts: &[f64]) -> f64 {
    parts.iter().product()
}

fn main() {
    // Drill 2: 250M requests/day
    let avg = 250e6 / 86_400.0;
    println!("d2  avg {avg:.0}/s peak {:.0}/s", avg * 3.0);
    // Drill 3: 300M events/day, 120 B, 90 d, x3 replicas, 5x compression, 60% max fill
    let raw = 300e6 * 120.0 * 90.0;
    println!("d3  raw {:.2} TB, x3 {:.2} TB, compressed {:.3} TB, provision {:.2} TB",
        raw / 1e12, raw * 3.0 / 1e12, raw * 3.0 / 5.0 / 1e12, raw * 3.0 / 5.0 / 0.6 / 1e12);
    // Drill 5: Little's law
    println!("d5  in flight {:.0}, pool-100 cap {:.0} rps", 3000.0 * 0.040, 100.0 / 0.040);
    // Drill 6: M/M/1
    for lambda in [450.0, 475.0] {
        let w = mm1_w_ms(500.0, lambda);
        println!("d6  lambda {lambda}: W {w:.1} ms, p99 {:.1} ms", w * 100f64.ln());
    }
    // Drill 7: series availability
    let a = series(&[0.9995, 0.999, 0.9999]);
    let year_h = 365.25 * 24.0;
    println!("d7  {:.5} -> {:.1} h/yr; without the 99.9% dep: {:.5} -> {:.2} h/yr",
        a, (1.0 - a) * year_h, 0.9995 * 0.9999, (1.0 - 0.9995 * 0.9999) * year_h);
    // Drill 8: burn rate
    let burn = 0.005 / (1.0 - 0.9995);
    println!("d8  budget {:.1} min, burn {burn:.1}, exhaust {:.0} h, 6h consumes {:.1}%",
        (1.0 - 0.9995) * 30.0 * 1440.0, 720.0 / burn, burn * 6.0 / 720.0 * 100.0);
    // Drill 9: fan-out tail
    println!("d9  N=50: {:.1}%, max per-backend slow prob {:.4}%",
        (1.0 - 0.99f64.powi(50)) * 100.0, (1.0 - 0.99f64.powf(1.0 / 50.0)) * 100.0);
    // Drill 10: capacity
    let per_node = 2000.0 * 0.6;
    println!("d10 nodes for N: {:.0}", (12000.0f64 / per_node).ceil());
    // Drill 11: cache
    println!("d11 cache {:.0} GB, with 20% free {:.0} GB", 50e6 * 480.0 / 1e9, 50e6 * 480.0 / 1e9 / 0.8);
    // Drill 12: chat
    println!("d12 {:.0} GB/day, {:.1} TB/yr, x3 {:.1} TB, conns {:.0} GB",
        20e6 * 40.0 * 200.0 / 1e9, 20e6 * 40.0 * 200.0 * 365.0 / 1e12,
        20e6 * 40.0 * 200.0 * 365.0 * 3.0 / 1e12, 5e6 * 50e3 / 1e9);
    // Drill 14: backup window
    println!("d14 raw {:.0} s, usable {:.0} s", 100e9 * 8.0 / 1e9, 100e9 / 110e6);
    // Drill 16: cold cache
    println!("d16 warm {:.0} qps, cold overload {:.1}x, min hit ratio {:.1}%",
        11_600.0 * 0.05, 11_600.0 / 3000.0, (1.0 - 3000.0 / 11_600.0) * 100.0);
    // Drill 17: retries
    println!("d17 {}x, budgeted {:.3}x", 3u32.pow(3), 1.1f64.powi(3));
    // Drill 20: failover
    println!("d20 {:.0} failed creates at peak, {:.2}% of a 99.9% 30d budget", 116.0 * 45.0,
        45.0 / (0.001 * 30.0 * 86_400.0) * 100.0);
}
```

Output: d2 avg 2894/s peak 8681/s; d3 raw 3.24 TB, x3 9.72 TB, compressed 1.944 TB, provision 3.24 TB; d5 in flight 120, pool-100 cap 2500 rps;
d6 W 20.0 ms / p99 92.1 ms and W 40.0 ms / p99 184.2 ms; d7 0.99840 -> 14.0 h/yr, without the dependency 0.99940 -> 5.26 h/yr;
d8 budget 21.6 min, burn 10.0, exhaust 72 h, 6h consumes 8.3%; d9 39.5%, 0.0201%; d10 10 nodes (then 15 with zone loss, drill 10b);
d11 24 GB / 30 GB; d12 160 GB/day, 58.4 TB/yr, 175.2 TB, 250 GB; d14 800 s / 909 s; d16 580 qps, 3.9x, 74.1%; d17 27x, 1.331x;
d20 5,220 failed creates, 1.74%.
