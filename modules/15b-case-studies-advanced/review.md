# Module 15b review: self-check and interview prompts

Answer from memory first. Score each question 2 (complete), 1 (right idea, missing a mechanism or number), 0. 22 questions, 44 points; below 34 means rereading the
README sections named in brackets.

## Part A: Self-check questions

**1. Why is a timeout from the PSP not a failure, and what do you persist before calling it?** [2]
<details><summary>Answer</summary>
The charge may have succeeded; the response was lost. Persist the payment intent with a deterministic PSP idempotency reference (derived from the payment id, never regenerated) before the call; on timeout the state is
`UNKNOWN`, resolved by querying the PSP with the same reference or by the webhook/settlement path. Marking it failed and retrying with a new reference double-charges.
</details>

**2. What are the ledger invariants and how are they enforced?** [2]
<details><summary>Answer</summary>
Every ledger transaction has at least two lines and sums to zero per currency; lines are append-only (corrections are new transactions); balances equal the sum of lines. Enforce through a single-transaction write, deferred
constraints or a checker query run continuously (`GROUP BY txn_id, currency HAVING sum(amount) <> 0`), plus periodic recomputation of balances from lines.
</details>

**3. How do you remove the hot-account bottleneck?** [2]
<details><summary>Answer</summary>
One row updated by every payment serializes on its lock: ceiling `1/hold_time` (500/s at 2 ms). Spread across sub-accounts (e.g., 16) summed at read time, or make the ledger append-only and roll balances up asynchronously.
</details>

**4. Describe the three-way reconciliation and classify exceptions.** [2]
<details><summary>Answer</summary>
Join ledger, PSP settlement report and bank statement on the PSP reference. Classes: missing in settlement, extra in settlement, amount mismatch, timing differences (settles after T+n), duplicate. Auto-resolve known timing
and fee differences, route the rest to humans, and measure the exception rate.
</details>

**5. Why is the ride-hailing geo index small yet the system still sharded?** [3]
<details><summary>Answer</summary>
1M drivers x 100 B is about 100 MB, so memory is irrelevant. The load is 250k location updates/s (CPU and I/O), and sharding by city gives blast-radius isolation and locality. Drivers re-announce, so index loss recovers in about two
update intervals without disk restore.
</details>

**6. How does a nearby search with ring expansion stay correct?** [3]
<details><summary>Answer</summary>
Scan the home cell and rings outward; stop only when the k-th best distance found is less than the minimum distance from the query point to the next ring's boundary. Scanning only the home cell misses closer drivers across cell
edges (recall below 1). Cell size is a U-shaped latency curve.
</details>

**7. How do you prevent two offers to one driver?** [3]
<details><summary>Answer</summary>
A compare-and-set on driver state (`UPDATE ... SET state='OFFERED' WHERE id=? AND state='FREE'`); only the winner sends the offer; accept and expire are also CAS transitions; every request ends in a terminal state.
</details>

**8. What is surge pricing as a control system and how do you smooth it?** [3]
<details><summary>Answer</summary>
A delayed-feedback loop: multiplier raises price which shifts demand and supply with lag, so naive proportional control oscillates. Smooth with per-cell demand/supply ratios over windows, bounded step per tick (e.g., 0.2), a cap, hysteresis and a stale-surge fallback; lock the quote for the trip.
</details>

**9. Why do uploads bypass the API tier, and how does resume work?** [4]
<details><summary>Answer</summary>
Presigned multipart direct to object storage keeps gigabytes out of app servers (memory, threads, LB timeouts). The session records parts; `ListParts` or the session's `parts_received` tells the client what to re-send; completion
with the ordered ETag list makes the object appear atomically; verify checksum; lifecycle rule aborts stale uploads.
</details>

**10. Compute the speedup of a chunk-parallel transcode and name the limit.** [4]
<details><summary>Answer</summary>
Amdahl: `T(W) = T_serial + T_parallel / min(W, cores)`. Example 0.5 s serial and 6.4 s parallel: asymptote 13.8x; 16 workers give 7.7x. Reduce the serial split and merge steps; idempotent deterministic chunk outputs let retries and
duplicate execution be harmless.
</details>

**11. Origin-shield arithmetic and why immutable segments?** [4]
<details><summary>Answer</summary>
Tiers multiply misses: 15% x 30% x 40% = 1.8% reaches origin. A shield collapses cross-region duplicates into one fetch per object. Immutable content-addressed or versioned segments never need invalidation; only manifests are mutable with short TTLs.
</details>

**12. How does a scheduler claim jobs without double dispatch, and what does fencing add?** [5]
<details><summary>Answer</summary>
`SELECT ... FOR UPDATE SKIP LOCKED` batches with a unique `(job, scheduled_for)`; the claim sets a lease and increments a token. A worker that pauses past its lease may resume; completion requires the current token (409 if stale), so
only one attempt's effect lands. The promise is at-least-once execution plus idempotent effects, not exactly-once.
</details>

**13. Which clock does a scheduler trust, and what is cron clustering?** [5]
<details><summary>Answer</summary>
The database's time (one authority); dispatcher-local clocks skew and fire early or late. Cron clustering: many jobs share round times (hour boundary), so peak fire rate is far above the average (17k/s versus 2.8k/s in the lesson), and
capacity and lateness SLOs are set by the cluster.
</details>

**14. Why does autocomplete use an immutable index with hot swap?** [6]
<details><summary>Answer</summary>
Reads dominate and the data is rebuilt from logs hourly; an immutable top-k structure (trie or sorted array) needs no locks, can be built offline, validated and swapped atomically; sharding is for throughput, not capacity (10-20 GB fits
in memory). Blocklists use a fast overlay applied at query time (effective within a minute).
</details>

**15. What constrains crawler throughput besides bandwidth?** [6]
<details><summary>Answer</summary>
Politeness: at most 1 request/s per host means 11.6k pages/s needs at least 11.6k hosts in rotation; a frontier of per-host queues with `next_allowed_at`; dedup (Bloom 9.6 bits/URL at 1%) with the false-positive consequence;
DNS caching; spider-trap limits; robots.txt caching; recrawl by change rate.
</details>

**16. State convergence and intention preservation for collaborative editing, and TP1 versus TP2.** [7]
<details><summary>Answer</summary>
Convergence: all replicas hold identical text after all ops are delivered. Intention preservation: an op lands where its author meant relative to concurrent edits. TP1 (transforming against each other yields the same state) suffices with a
central ordering server; TP2 is required for peer-to-peer OT and is notoriously hard; CRDTs (sequence CRDTs with per-character identifiers) avoid transforms at the cost of metadata and tombstones.
</details>

**17. Why must insert tie-breaks exist, and how do you test convergence?** [7]
<details><summary>Answer</summary>
Two concurrent inserts at the same position must be ordered deterministically (by client id or position id) or replicas diverge. Test with a randomized multi-client fuzzer over delays, reorders, duplicates and reconnects across hundreds of seeds,
asserting identical final text and that replay from log equals the live state.
</details>

**18. What drives metrics-system cost, and what are the cardinality rules?** [8]
<details><summary>Answer</summary>
Active series count (head memory about 1-3 KB per series) and sample rate; bytes per sample is small (about 1.4-1.5 B with delta-of-delta and XOR). Cardinality is the product of label values; enforce per-tenant series limits that reject new series
while existing ones ingest; unbounded labels (user id, request id) belong in logs or traces. Percentiles cannot be averaged across hosts; store histograms or sketches.
</details>

**19. Explain the stale-set race in cache-aside and the mitigations.** [9]
<details><summary>Answer</summary>
Reader misses and reads old value from the DB; a writer updates the DB and deletes the cache key; the reader then sets the old value: the cache holds stale data until TTL. Mitigate with leases (the delete invalidates outstanding lease tokens),
versioned values compared at set time, short TTLs as a backstop, and delayed double delete as a last resort.
</details>

**20. How do you guarantee zero oversell under a 20k rps spike?** [10]
<details><summary>Answer</summary>
The database predicate is the safety: a single atomic statement `UPDATE ... SET available = available - 1 WHERE available >= 1` plus a CHECK constraint. Everything else is load control: static seat-map snapshots from cache (over 95% of traffic), a waiting room
at a fixed admit rate, bucketed counters, a sold-out flag served from memory. Holds expire via a reaper job (liveness only; correctness never depends on it). Per-row throughput ceiling is `1/hold_time`.
</details>

**21. Which data classes tolerate LWW in multi-region, which need escrow, which a single home?** [11]
<details><summary>Answer</summary>
LWW or merge for profiles and sessions (with HLC to bound skew), add-wins set for carts, escrowed quotas (per-region inventory blocks) for inventory, a single home region with epoch fencing for orders and payments (zero acknowledged loss);
home promotion requires a majority vote and a fencing epoch.
</details>

**22. What does replication not protect against?** [11]
<details><summary>Answer</summary>
Replicated corruption: a bad deploy, a bad migration or a malicious delete is copied to every region quickly. Defend with point-in-time recovery, delayed replicas, backups tested by restore, and change controls.
</details>

---

## Part B: Interview prompts and scoring

45 minutes each. Use the 100-point rubric of README section 1 (requirements 10, estimation 15, API and data model 15, architecture 15, deep dives 20, failure analysis 15, trade-offs and evolution 10); 70 is competent, 85 is staff-level.
Deduct automatically for unquantified claims and for any component without a failure story.

**Prompt 1: Design a payments system** for 50M payments/day with refunds, payouts and webhooks. Variation: add a second PSP.
**Prompt 2: Design ride hailing** with dispatch and surge for 10M trips/day. Variation: 10x drivers and 1 s update interval.
**Prompt 3: Design a ticketing flash sale** for 50k seats and 2M users. Variation: seats are individually selectable on a map.
**Prompt 4: Design a multi-region active-active e-commerce platform** with RTO under 5 minutes. Variation: the regulator requires EU data to stay in the EU.

Also practice: video pipeline, job scheduler, autocomplete/crawler, collaborative editing, metrics system, distributed cache and CDN.

| Prompt | Estimation anchors | Must-have deep dives | Fatal omissions |
|---|---|---|---|
| 1 | 579/s average, 1.7k/s peak, 200M ledger lines/day, 14.6 TB/year | Persisted PSP idempotency reference; UNKNOWN state; double-entry invariants; hot account; reconciliation classes; PSP webhooks at-least-once and unordered | Retrying with a new reference; floats for money; no reconciliation |
| 2 | 250k location updates/s, 100 MB index, 350 trips/s peak, 80 GB/day | CAS on driver state; ring expansion stop bound; surge as smoothed feedback; quote lock; breadcrumbs to cheap storage | Sharding for memory; single-cell search; no double-dispatch story |
| 3 | 167k req/s seat-map reads (300k peak), 1.7k/s reservations, per-row ceiling `1/hold_time` | DB predicate as safety; waiting room; cache and single-flight; holds, reaper, confirm-payment ordering; fairness and bots | Oversell possible; locking in the app tier only; sold-out answered by the DB |
| 4 | RTTs 80/170/230 ms; `(N-1)/N` capacity; async lag times write rate for RPO | Per-data-class strategy (LWW/HLC, escrow, home region with epoch); partition behavior; failover with fencing; headroom and quotas; measured convergence | Global LWW for orders; no RPO statement; ignoring corrupted data replication |

Interviewer hints: ask "what is the invariant and what enforces it?"; "what happens if this component is slow, not dead?"; "which number forced this box?"; "how do you know it works" (the test you would run). Score, list the two weakest dimensions, repeat the matching
drills and labs, retry in a week.
