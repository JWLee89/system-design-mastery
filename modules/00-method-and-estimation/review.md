# Module 00 review: self-check questions and interview prompts

Part 1 has 22 questions. Answer each aloud or in writing before opening the answer. Aim for **at least 18 correct without notes** before you move to module
01; revisit the section of `README.md` named in each answer for those you miss. Part 2 has four interview-style prompts with a scoring rubric; do them
timed, then score yourself (or a peer) honestly.

Constants: 86,400 s/day; 2.592M s per 30-day month; 8,766 h per year; decimal units unless stated.

---

## Part 1: Self-check questions

### Q1. Why must estimation come before choosing components?

<details><summary>Answer</summary>

Because the numbers decide which problems are hard. A ten-minute calculation often shows that the problem fits on one well-provisioned node (so the boring design wins)
or that one specific part (a fan-out, a hot key, 500 TB of storage) needs a redesign (so the effort goes there). Choosing technology first backfills the estimate to
justify it ("anchoring on a favorite technology"). Rule: write the estimate before naming components, and make every box in the architecture cite a number. (README section 1, 4, 8.)
</details>

### Q2. List the nine steps of the design framework and say which three feedback loops exist.

<details><summary>Answer</summary>

1 Clarify requirements (functional, non-functional, scale, constraints). 2 Estimate. 3 API and entities. 4 Data model and access patterns. 5 High-level design.
6 Deep dives on the hardest 1-3 parts. 7 Failure analysis. 8 Trade-offs recorded. 9 Evolution (what changes at 10x and the trigger metric). Loops: failure analysis can add
requirements (a degraded mode); deep dives can show the estimate was wrong; the high-level design can show the API is awkward. (Section 2-3.)
</details>

### Q3. Convert: 1 million requests/day, 100 million/day, 1 billion/day into QPS.

<details><summary>Answer</summary>

1M/day = 11.6/s (about 12); 100M/day = 1,157/s (about 1,160); 1B/day = 11,574/s (about 11,600). Shortcut: 1 request per second sustained is 2.6M requests per month. (Section 4.2.)
</details>

### Q4. What is a peak factor, what values are typical, and when is it the wrong tool?

<details><summary>Answer</summary>

Peak QPS divided by the daily mean QPS. Typical: 2-4x for a consumer app in one time zone, 1.5-2.5x for a global one, 3-6x on a 24 h average for B2B business-hours traffic, 10-100x
for event spikes (sales, push notifications) lasting minutes. It is the wrong tool when the burst source is your own scheduler (a push to 20M users at 9:00): then the
peak is set by how fast you choose to deliver, and the question is a delivery-rate target, not a factor. Always find the burst source. (Section 4.3.)
</details>

### Q5. A hand estimate says 100 bytes per row. Name four things that make real storage larger.

<details><summary>Answer</summary>

Row/tuple headers (PostgreSQL: 23 bytes padded to 24, plus a 4-byte line pointer; 8 KiB pages with a page header); alignment padding; secondary indexes (20-100% or more, 16-40+ bytes
per entry per index); replication (x2-x3); MVCC bloat and dead tuples; free space you must keep (60-70% max fill; LSM compaction transient space up to 2x); backups and WAL/log retention.
Offsetting: compression (columnar 5-10x, row stores 1.5-3x). The lab 7 result: heap plus indexes was about 1.5-2x the CSV text for the users table. (Section 4.3, labs 6-7.)
</details>

### Q6. How many MB/s is 1 Gbps, and how long does it take to move 1 TB over it?

<details><summary>Answer</summary>

125 MB/s raw, about 110 MB/s usable. 1 TB = 1e12 B: 8,000 s (2.2 h) raw, about 9,100 s (2.5 h) at 110 MB/s. The classic slip is bits versus bytes (an 8x error).
</details>

### Q7. State Little's law and give two engineering uses.

<details><summary>Answer</summary>

L = lambda x W: mean number in system equals arrival rate times mean time in system; valid for any stable system, any distribution. Uses: (1) concurrency sizing: 2,000 req/s at 50 ms is 100
in flight, so a pool/thread count must exceed 100; (2) bounding throughput: a client cap of 256 in flight at 100 ms latency cannot exceed 2,560 req/s; also a thread pool of 200 with a 500 ms
dependency stall yields at most 400 req/s. Also used to cross-check a measurement (in-flight x ... must equal rate x latency).
</details>

### Q8. Why is 80% utilization not "20% spare capacity"? Give the M/M/1 numbers.

<details><summary>Answer</summary>

Queueing delay grows hyperbolically: in M/M/1 mean time in system W = S/(1-rho). At rho = 0.5 W = 2S; 0.8 -> 5S; 0.9 -> 10S; 0.95 -> 20S; 0.99 -> 100S. Variability in service time or bursty arrivals makes it worse;
pooled servers (M/M/c) soften it. So plan for 50-70% at peak, and autoscaling that triggers at 85% reacts after latency has already exploded. (Section 5.4, lab 5.)
</details>

### Q9. In M/M/1 at 90% utilization with a 1 ms service time, what are the mean and p99 time in system?

<details><summary>Answer</summary>

mu = 1,000/s, lambda = 900/s; W = 1/(mu - lambda) = 10 ms; sojourn time is exponential with rate 100/s so p99 = ln(100) x 10 ms = 46 ms (4.6x the mean).
</details>

### Q10. What is coordinated omission and how does `sdm load http` avoid it?

<details><summary>Answer</summary>

A closed-loop load generator waits for each response before sending the next request, so when the server stalls the generator stops generating load and records few slow samples: reported percentiles look
fine while real arrivals would be queueing. `sdm load http` is open loop: requests are scheduled at the target rate regardless of responses, and latency is measured from the intended send time. The visible
tell: `dropped_client` rises if the concurrency cap binds, and latency from the intended send time includes queueing. (Section 5.6; Gil Tene.)
</details>

### Q11. A request fans out to 100 backends in parallel and waits for all. Each is slower than its own p99 on 1% of calls. What fraction of requests sees a slow call?

<details><summary>Answer</summary>

1 - 0.99^100 = 63.4%. So the median user request is already as slow as a backend's p99. Assumes independence; correlated slowness is worse. Mitigations: lower fan-out, tight deadlines with partial results, hedged
requests after about the p95 (roughly 5% extra load), caching. ("The Tail at Scale", Dean and Barroso, 2013.)
</details>

### Q12. How much downtime per 30 days is allowed at 99.9%, 99.95%, 99.99%?

<details><summary>Answer</summary>

(1 - A) x 43,200 min: 99.9% -> 43.2 min; 99.95% -> 21.6 min; 99.99% -> 4.32 min. Per year (8,766 h): 8.77 h, 4.38 h, 52.6 min. At 99.99% and above, humans cannot be the recovery mechanism: detection and failover must be automatic.
</details>

### Q13. Five independent dependencies at 99.9% are all required. What is the composite availability, and what is the best lever?

<details><summary>Answer</summary>

0.999^5 = 0.99501, so 99.5%: about 43.7 hours of downtime per year (4.4x one dependency's 8.77 h). Best lever: remove dependencies from the critical path by degrading gracefully (cache, serve stale, skip the
optional component), not buying a fifth nine on one component. Parallel redundancy only helps for independent failures; correlated failures (shared deploy, config, region) dominate in practice.
</details>

### Q14. Define SLI, SLO and SLA and say how they relate.

<details><summary>Answer</summary>

SLI: a measured ratio of good events to valid events from the user's viewpoint (for example fraction of requests with status below 500 and latency under 300 ms). SLO: a target for an SLI over a window (99.9% over rolling 30 days); an internal decision tool.
SLA: a contract with consequences, usually looser than the SLO so there is margin before penalties. Error budget = 1 - SLO. (Section 6.2.)
</details>

### Q15. What is burn rate? What does "14.4x over 1 hour" mean for a 30-day SLO?

<details><summary>Answer</summary>

Burn rate = observed error ratio / allowed error ratio (1 - SLO). Burn 1 consumes exactly the whole budget by the end of the window. 14.4x for one hour consumes 14.4 x 1 / 720 = 2% of the 30-day budget; for a 99.9% SLO that is an error
ratio of 1.44%. The recommended alerts (SRE Workbook) are page at 14.4x/1 h (2%), page at 6x/6 h (5%), ticket at 1x/3 days (10%), each with a shorter confirming window.
</details>

### Q16. Why is "measure the SLI at the load balancer or client" better than in the application?

<details><summary>Answer</summary>

The app cannot see requests that never reach it (dropped at the LB, timeouts, connection failures, queueing before accept), and hung requests may produce no status at all. Lab 8's `hang` mode produces only timeouts: a status-code-only
SLI sees nothing wrong. Compute SLIs as good/total from the user's side, count timeouts and resets as bad, and merge histograms rather than averaging percentiles across hosts.
</details>

### Q17. What do CAP and PACELC say, and what do they not say?

<details><summary>Answer</summary>

CAP (Gilbert and Lynch 2002, from Brewer's conjecture): during a network partition a system must choose between linearizable consistency and availability for the affected operations. PACELC (Abadi 2012): if Partition, choose A or C;
Else (normal operation) choose Latency or Consistency. They say nothing about the no-partition case in CAP; in normal operation most consistency decisions are latency decisions (coordination round trips). They are not an argument-ender: you must still say which anomalies users see and for how long.
</details>

### Q18. Why does an fsync-per-commit database top out at a few hundred to a few thousand commits per second, and what fixes it?

<details><summary>Answer</summary>

A durable commit waits for the device to confirm the write; fsync costs about 50 us to a few ms (lab 2). With one commit per fsync the rate is about 1/fsync_time. Group commit lets many concurrent transactions share one flush (100 transactions sharing
a 2 ms flush cost 20 us each), so adding clients raises throughput while per-commit latency rises only modestly. Relaxing durability (`synchronous_commit = off`) removes the wait at the cost of losing a bounded window (about three `wal_writer_delay` periods) of acknowledged commits on a crash. Faster devices with power-loss protection reduce the cost.
</details>

### Q19. What decides whether a cache is worth it, and how do you size it?

<details><summary>Answer</summary>

The skew of the access distribution decides the hit ratio per byte of cache. With Zipf(1.1) over 1M keys, caching the hottest 1% gives about 82% ideal hit ratio; with Zipf(0.8) the same 1% gives about 36%; uniform gives 1%. Size the working set (hot keys x
(value + 50-100 B overhead)), not the data set; verify with `sdm gen keys` + `sdm sim cache --sweep`. Also size the database for the **cold-cache** miss rate (a restart can multiply database load 4-10x). Without a measured or modeled hit ratio, "add a cache" is a guess.
</details>

### Q20. What belongs in an ADR, and what makes a trade-off section useful?

<details><summary>Answer</summary>

ADR: title, status, date, context (with numbers and constraints), options, decision, consequences (positive and negative), and **revisit when** (a metric and a threshold). Immutable once accepted; supersede instead of editing.
A trade-offs section lists real alternatives with criteria tied to the requirements, the numbers or measurements that separate them, the decision, and what would change it. A design doc with no rejected alternatives is an announcement. (Section 7.)
</details>

### Q21. Your estimate has 8 assumptions. How do you decide which ones to spend time on?

<details><summary>Answer</summary>

Sensitivity analysis: vary each assumption by 3x up and down and see which results change a design decision (one node versus sharded; cache versus no cache; sync versus async). Spend measurement effort on those, report ranges
("peak reads 8-20k/s; design for 20k, alert at 12k") instead of false precision, and pad once at the end, not on every factor. Unvalidated per-node capacity ("a node does 50k QPS") is usually the largest unforced error: measure on your schema and hardware.
</details>

### Q22. Interview versus real world: what transfers and what does not?

<details><summary>Answer</summary>

Transfers: the framework, estimation, trade-off vocabulary, naming the bottleneck, stating what you would measure. Does not: reaching for the most impressive architecture. Real projects have hidden constraints (team skills, existing systems, compliance, budget), measurable scale, migration instead of greenfield, and are judged on whether the system ships, runs and survives.
The senior move is usually to remove a component; the best design is the most boring one that meets the quantified NFRs with a named evolution path. (Section 9.)
</details>

---

## Part 2: Interview-style prompts and scoring rubric

Time yourself. Talk through (or write) your answer as you would to an interviewer who answers clarifying questions with the facts given below. Do not look at the lesson. After finishing, score with the rubric.

### Prompt 1 (45 minutes): Design a URL shortener

"Design a service that creates short links and redirects. We expect 100 million new links a month. Links are kept for 5 years. Redirects must be fast and highly available."

Interviewer facts if asked: read:write is about 100:1; custom aliases are a "could"; analytics are out of scope; users are global but the first launch is in one region; the team is four engineers who know PostgreSQL; 1 minute of lost click counts is fine, lost links are not.

<details><summary>What a strong answer contains</summary>

* Clarification: functional (create, redirect, optional alias, expiry), non-goals (analytics), NFRs with numbers (redirect p99 under 50 ms server-side; 99.95% redirect availability; no acknowledged link lost; unguessable or non-enumerable codes).
* Estimation: 38.6 writes/s average, about 116 peak; 3,860 reads/s average, about 11,600 peak; 6e9 records over 5 years at about 500 B = 3 TB, x3 = 9 TB, about 14 TB with index and slack; bandwidth about 46 Mbit/s; 7 base62 characters give 3.5e12 codes, so 0.17% used at the end: random generation with a uniqueness constraint and retry. Conclusion: writes are tiny, reads cacheable, sharding is a growth item (14 TB), not a day-one need.
* API: `POST /v1/links` with idempotency key, `GET /{code}` returning 301/302 (trade-off: 301 is cached by browsers, reducing load but preventing later changes and counting), error semantics.
* Data model: access patterns first (get by code, list by owner); a `links(code PK, long_url, owner_id, created_at, expires_at)` table; unique index; code generation options compared (random, counter with Base62, hash with collision handling) with numbers.
* Architecture: LB, stateless app tier, cache for hot codes, PostgreSQL primary plus replicas. Each box justified by a number.
* Deep dive: code generation without a hot sequence; cache hit ratio and cold-start; redirect availability during DB failover (cache TTL plus replicas).
* Failure: DB failover, cache restart storm, slow dependency, abuse (enumeration, spam), hot keys.
* Evolution: triggers (writes above 2k/s, storage above 20 TB), shard by code hash, keep code in every table.
</details>

### Prompt 2 (45 minutes): Design a news feed

"Design the home feed for a social app with 100 million daily active users. Each user follows about 200 accounts on average; some accounts have tens of millions of followers. Users post about once every two days and open the feed ten times a day. A new post should appear in followers' feeds within about 10 seconds."

Interviewer facts: feed is reverse chronological in v1; media is stored elsewhere; read latency target p99 300 ms; the product can accept that very large accounts' posts show up slightly later.

<details><summary>What a strong answer contains</summary>

* Estimation: 50M posts/day = 579/s average, 1,740 peak; feed opens 1B/day = 11.6k/s average, 34.7k peak; fan-out on write averages 200 x 579 = 116k feed inserts/s (350k peak); a 50M-follower post is 50M inserts (500 s at 100k/s).
* The central insight: neither pure push (celebrity) nor pure pull (200-way merge tail latency, 1 - 0.99^200 slow fraction) survives; hybrid with a follower-count threshold chosen from the freshness SLO.
* Data model: follow graph (skewed), post store, per-user feed list (bounded, newest 500 entries of 24 B each = 1.2 TB for 100M DAU, x3 for replication); cache of hot feeds.
* Deep dives: fan-out workers and queues with priorities (so a celebrity post does not starve everyone), pagination with cursors, ranking out of scope, handling deletes.
* Failure: fan-out backlog (detect via queue lag against the 10 s freshness SLI), cache loss, slow shard in merge, retry amplification, abuse.
* Trade-offs: push versus pull versus hybrid with numbers; consistency (own posts visible immediately by reading the author's own posts directly).
</details>

### Prompt 3 (20 minutes, estimation only): Size a chat service

"A messaging app has 20 million daily active users. Estimate load, storage and connection capacity, then tell me the three design decisions your numbers force."

Interviewer facts: 40 messages sent per user per day, 200 bytes each with metadata, average 3 recipients, 1 year of retention, 25% of DAU online at the evening peak.

<details><summary>What a strong answer contains</summary>

* 800M messages/day = 9.26k/s average, about 28k/s peak (factor 3); deliveries about 83k/s peak.
* Storage 160 GB/day, 58 TB/year, 175 TB replicated (about 260 TB with index/slack); disks at 60% fill.
* 5M concurrent connections at about 50 KB = 250 GB RAM, so a fleet of dozens of gateway nodes; reconnect storms after a gateway restart (5M reconnects) as a failure mode.
* Decisions: partition by conversation (ordering per room); separate the connection tier from storage; the write rate is modest, but storage growth and connection fan-out dominate; offline delivery needs a durable per-user queue.
* Shows ranges, states assumptions, states which assumption dominates (messages per user per day, connections per node), and what to measure.
</details>

### Prompt 4 (30 minutes): Review this proposal

"A team proposes, for a new internal invoicing tool with 4,000 users: Kafka, Cassandra, 14 microservices on Kubernetes, and active-active in two regions. Peak load is about 40 writes/s and 300 reads/s; data is expected to reach 3 TB in 5 years. Review the design and tell me what you would ask and what you would recommend."

<details><summary>What a strong answer contains</summary>

* Starts with requirements: what availability, RPO and RTO does an invoicing tool need? Who operates it? Constraints (team size, skills, compliance)?
* The numbers: 40 writes/s and 300 reads/s are one node's work (a single well-provisioned PostgreSQL primary does thousands of writes/s; 3 TB fits on one machine). Storage with x3 replication is 9 TB; trivial.
* Challenges each component with a number: Kafka and Cassandra address throughput/scale that does not exist; 14 services means 14 deploy pipelines, network hops with tail and availability costs (series availability), and a team too small to own them; multi-region active-active introduces conflict resolution and latency for a 4,000-user tool.
* Recommends the boring design: modular monolith or two services, PostgreSQL primary with a replica and backups (PITR), maybe a queue for async jobs; multi-AZ rather than multi-region; documents the evolution path and triggers (writes above 2k/s, 20 TB, or p99 CPU above 60% for 14 days).
* Keeps correctness first: invoicing implies idempotency, an audit trail, and money precision.
* Rates feedback as blocking / strong suggestion / nit and is respectful ("reviews the design, not the person").
</details>

### Scoring rubric (use for each prompt)

Score each dimension 0-4; multiply by the weight. Maximum 100 per prompt.

| Dimension (weight) | 4: Strong | 3: Good | 2: Adequate | 1: Weak | 0: Missing |
|---|---|---|---|---|---|
| Clarification and NFRs (x4) | Asks the right questions in 3-5 minutes; writes testable NFRs with numbers; states non-goals and labels every assumption | Good questions; most NFRs quantified | Some questions; NFRs vague in places | Jumps to design with few assumptions | None |
| Estimation (x6) | Correct arithmetic with units; average and peak, read and write; storage with replication and overhead; ends with a conclusion that changes the design; gives ranges; names the dominant assumption | Correct and complete, conclusion present but not tied to the design | Order-of-magnitude right, gaps (no peak, no overhead) | Errors above 3x or no conclusion | No estimation |
| API, data model, access patterns (x3) | Access patterns first, keys and ERD, idempotency and retry semantics | Solid with one gap | Schema without access patterns | Names tables only | None |
| High-level design (x3) | 5-9 components, every box justified by a number, one read and one write path traced with latency | Components justified mostly; paths traced | Standard boxes, weak justification | Technology list | None |
| Deep dive (x4) | Picks the hardest part from the numbers and goes to mechanism: algorithm, data structure, failure behaviour, with numbers | Deep on a reasonable part | Surface-level on the right part, or deep on the wrong part | Hand-waving | None |
| Failure analysis (x3) | Component dying, slow (not dead), overload, cold start, duplicates; detection and mitigation for each; names retry budgets and timeouts | Most categories covered | Only dead components | One generic sentence | None |
| Trade-offs and evolution (x2) | At least 3 decisions with options, criteria, revisit triggers; 10x plan with a metric | Trade-offs stated; weak triggers | One trade-off | Opinions without criteria | None |

Total = sum of (score x weight). The weights sum to 25, so a perfect 4 on every dimension is 4 x 25 = 100.

Bands: **85-100** ready to interview or lead a design review at this topic level; **70-84** solid, rework the lowest two dimensions and repeat the prompt with a new product; **50-69** the method is not yet reflexive: redo labs 4, 5 and 7 and drills 2-10, then retry;
**below 50** repeat the module's days 1-2 before continuing.

Self-scoring discipline: write the score and one sentence of evidence per dimension, then list the two numbers or facts you got wrong or omitted. For prompt 4 the single most common failing is validating the proposed architecture instead of questioning it with the numbers; cap the total at 60 if
the answer accepts the proposal without computing the load.
