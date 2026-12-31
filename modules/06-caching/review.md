# Module 06 review: caching

Part 1 is twenty-four self-check questions: answer aloud or on paper first, then open the answer. Part 2 is four
interview-style prompts with a scoring rubric. References like "README 8.5" point at `README.md` in this directory.

## Part 1: Self-check questions

**Q1. State the golden rule of caching and a test that detects a violation.**

<details><summary>Answer</summary>

The cache is never the source of truth: it can be emptied at any moment without data loss, and the system stays correct (only slower).
Test: run the acceptance suite, then `FLUSHALL` the cache and run it again; behaviour must be identical except for latency. If any
data disappears, you have a database that you call a cache (for example sessions or carts stored only in Redis).
</details>

**Q2. Why does cache-aside delete the key on write instead of writing the new value into the cache?**

<details><summary>Answer</summary>

Deletes are idempotent and order-insensitive. Updating the cache depends on cache writes being applied in the same order as database commits, which
two concurrent writers do not guarantee (race C: W1 commits first, W2 second, but W2's `SET` lands before W1's, leaving the older value
cached until TTL). Deleting also avoids computing a derived value no reader may want.
</details>

**Q3. Write-then-delete is the standard fix. Describe the interleaving in which it still leaves a stale entry, and what must be true for it to happen.**

<details><summary>Answer</summary>

Reader misses and reads the old row (v1); writer commits v2 and deletes the key; reader then `SET`s v1. This requires the reader to be paused
between its DB read and its cache write for longer than the writer's commit-plus-delete (GC pause, slow network, CPU scheduling, a lagging replica). It is rare per request
but at 20,000 reads/s it happens regularly. Mitigations: TTL (bound), delayed double delete (heuristic), versioned compare-and-set fill with tombstones, leases, CDC.
</details>

**Q4. A team versions cache entries and fills with compare-and-set, yet stale values still appear. Name the most likely bug.**

<details><summary>Answer</summary>

The writer invalidates with a plain `DEL`. That erases the stored version, so a delayed filler carrying the old version finds no entry and
succeeds. The writer must leave a **tombstone carrying the new version** with a TTL longer than the longest fill delay, so that stale fills are rejected.
Secondary cause: the filler did not use the version it read from the database (it used a fresh clock value).
</details>

**Q5. If you invalidate on every write, why still set a TTL?**

<details><summary>Answer</summary>

Invalidations get lost (a crash between commit and `DEL`, a dropped pub/sub message, a failover that lost recent deletes, a bug in a derived key). The TTL converts
"stale forever" into "stale for at most T". Choose T as the maximum staleness the business accepts if every invalidation mechanism failed; invalidation then
makes the typical staleness milliseconds.
</details>

**Q6. Why can a cache be nearly useless on a uniform workload over a large keyspace, and what number do you look at first?**

<details><summary>Answer</summary>

With uniform access the hit ratio equals the fraction of keys cached (1% of keys gives 1% hits). Caches work because of skew. First measure the skew of your trace: the share of traffic taken by
the top 1%/10% of keys and the hit-ratio curve from `sdm sim cache --sweep`. For Zipf s = 1.0 over 10M keys a 500,000-key cache (5%) yields about 82%; for uniform it yields 5%.
</details>

**Q7. Hit ratio is 96%. Which percentile of the miss path is the system's p99?**

<details><summary>Answer</summary>

`q = 1 - 0.01 / (1 - h) = 1 - 0.01 / 0.04 = 0.75`: the **75th percentile of the miss path**. The system p99 is set by how fast the database answers at its median-to-p75 under load,
not by the cache. Only when `1 - h < 1%` does the p99 move into the hit path.
</details>

**Q8. Explain `no-cache`, `no-store`, `private`, `max-age` and `s-maxage`.**

<details><summary>Answer</summary>

`no-store`: do not store the response anywhere. `no-cache`: store it, but revalidate with the origin before every reuse (it does not mean "do not cache").
`private`: only the end user's cache may store it, shared caches (CDN, proxy) must not. `max-age=N`: fresh for N seconds in any cache. `s-maxage=N`: freshness for shared caches only,
overriding `max-age` there. Revalidation uses `ETag`/`If-None-Match` and a `304` response with no body. `Vary` lists the request headers that are part of the cache key;
`Vary: Cookie` effectively disables shared caching.
</details>

**Q9. Compare stale-while-revalidate and XFetch as stampede defences.**

<details><summary>Answer</summary>

SWR keeps a soft TTL and a hard TTL: after the soft TTL, readers get the stale value immediately and one of them triggers a single background refresh. It hides miss
latency completely but serves stale data (bounded by hard TTL) and needs a single-refresher guarantee. XFetch needs no lock and serves no stale data: each reader
probabilistically recomputes before expiry with probability `exp(-(expiry - now) / (delta x beta))`, so one reader usually wins well before expiry; it costs a few
redundant recomputations, needs delta and expiry stored in the entry, and does nothing for cold keys.
</details>

**Q10. Why is in-process singleflight not enough in a fleet of 200 instances?**

<details><summary>Answer</summary>

It coalesces within one process only: a cold hot key produces up to 200 loads (one per instance). Fixes: a distributed lock or lease (one load cluster-wide, at the cost of extra
round trips and lock-expiry edge cases), early probabilistic refresh, serve-stale with a background refresher, or a request-collapsing proxy in front. Also note that followers still wait
for the leader, so singleflight protects the origin but not the followers' latency.
</details>

**Q11. What goes wrong with a Redis lock (`SET key token NX PX`) used to guard a cache fill?**

<details><summary>Answer</summary>

(1) The lock expires before a slow load finishes, so a second loader starts (make loads idempotent, size the lock TTL above the p99 load). (2) The holder crashes, and other readers
are blocked until the lock TTL (keep it short and make waiters fall back to loading or serving stale). (3) Releasing someone else's lock unless the release checks the token
(use a compare-and-delete script). (4) Waiters need a poll or backoff loop; a thundering herd of polls can itself be heavy. A lease issued by the cache server (Facebook's memcache leases) integrates
the same idea with the invalidation check.
</details>

**Q12. List three ways negative caching goes wrong.**

<details><summary>Answer</summary>

(1) Caching a transient error (timeout, 5xx) as "not found": a one-second outage becomes a minute of false 404s; cache only definitive not-founds. (2) A long negative TTL: a product created
shortly after the first miss stays invisible; use 30-60 s and delete the negative entry on insert. (3) Negative caching against random ids floods memory with entries
that are never read again; it only helps against repeated misses. Combine with input validation and a Bloom filter for random ids.
</details>

**Q13. What can a Bloom filter in front of the cache tell you, and what can it not?**

<details><summary>Answer</summary>

A "no" is definitive (the id does not exist: answer 404 without touching cache or database). A "yes" may be a false positive (1% at about 9.6 bits per key and 7 hash functions; 100M ids is about 120 MB).
A standard filter supports inserts only (deletions need a rebuild or a counting variant), so deleted ids still answer "yes" and fall through to a normal lookup, which is safe.
It does nothing for ids that exist in the filter's domain but not in the database unless you pre-register ids.
</details>

**Q14. One key takes 40% of reads and one Redis shard is at 100% CPU while the others idle. Diagnose and give three mitigations.**

<details><summary>Answer</summary>

Hot key: a key maps to one slot, so more shards do not help. Detect with per-shard ops/s skew, `redis-cli --hotkeys` (needs an LFU policy), `OBJECT FREQ` or sampled per-key
counters in the app. Mitigations: an in-process L1 for the hot key with a 1-5 s TTL (turns `R` into about `instances / TTL`), key replication (`k#0..k#R-1`, random replica on read, write to all),
reading from replicas, request collapsing at a proxy, `CLIENT TRACKING` with server-assisted invalidation, or splitting a large value. Also rule out a big key (`--bigkeys`).
</details>

**Q15. Why is `KEYS *` dangerous on Redis, and what do you use instead? What about deleting a 5M-element set?**

<details><summary>Answer</summary>

Commands execute on a single thread, so any O(n) command blocks every client: `KEYS *`, `SMEMBERS` on a huge set, a big `DEL`, a slow Lua script. Use `SCAN` (incremental, with a cursor)
and `UNLINK` (frees memory asynchronously) instead of `DEL`; watch `SLOWLOG` and `LATENCY DOCTOR`. I/O threads parallelise network read and write only, not command execution.
</details>

**Q16. Redis returns `OOM command not allowed when used memory > 'maxmemory'` on a cache. Likely causes?**

<details><summary>Answer</summary>

`maxmemory-policy noeviction` (the default) on an instance used as a cache; or a `volatile-*` policy while the cache keys have no TTL, so nothing is eligible for eviction.
Use an `allkeys-*` policy for a pure cache and set TTLs anyway. Also check for a few huge keys, and that `maxmemory` leaves headroom for replication buffers and fork copy-on-write.
</details>

**Q17. Why do `MGET` on keys of the same product fail on a Redis Cluster, and how do you fix it without creating a hot shard?**

<details><summary>Answer</summary>

Multi-key commands (and Lua scripts, transactions) need all keys in the same hash slot (`slot = CRC16(key) mod 16384`). Use hash tags: only the text inside `{...}` is hashed, so
`{product:42}:detail` and `{product:42}:price` share a slot. The risk is that all keys of a very popular tag live on one shard: tag by product id (many distinct tags), not by a coarse
category, or you create the hot shard yourself.
</details>

**Q18. Why can an asynchronous Redis failover break a cache that relies on explicit deletes?**

<details><summary>Answer</summary>

The promoted replica may lack the last writes, including the `DEL`s and tombstones for recent updates (replication is asynchronous; `WAIT` narrows but does not eliminate the gap). Old entries
the primary had already deleted can still exist on the replica and are served. The TTL backstop bounds the damage; stronger measures are versions compared against the database on a cheap check,
flushing keys younger than a threshold after failover, or CDC/outbox with replay.
</details>

**Q19. How do you keep per-instance L1 caches consistent, and what must you do when the invalidation channel reconnects?**

<details><summary>Answer</summary>

Short L1 TTL (1-5 s) as the baseline staleness bound, plus pub/sub broadcast of invalidations (Redis `PUBLISH`, Kafka, NATS) for speed, or `CLIENT TRACKING`, or a versioned key
checked every few milliseconds. Redis pub/sub has no replay, so on any reconnect you cannot know what you missed: **flush the whole L1** (or drop everything older than the disconnection) on reconnect.
</details>

**Q20. List four techniques for the cold-start problem and say which one protects the database best.**

<details><summary>Answer</summary>

Rolling deploys that keep the L2 warm; load-balancer slow start (HAProxy `slowstart`, Envoy slow start) to ramp a new instance's weight; preloading the known hot set (top-N by recent views) with jittered
TTLs and a rate limit; shadow reads; a persisted L2 snapshot (with staleness caveats). The strongest protection is not a warmup but **bounded origin concurrency and load
shedding**, which make the cold start safe whatever the cause; warmup then only shortens the pain.
</details>

**Q21. Choose an eviction policy for (a) a catalog with stable popularity and a nightly full scan, (b) an in-process cache in a latency-sensitive service, (c) a trending-news feed.**

<details><summary>Answer</summary>

(a) Plain LRU is polluted by the scan: use 2Q, ARC or an LFU/TinyLFU admission (or bypass population for the scan). Redis `allkeys-lfu` fits stable skew. (b) W-TinyLFU (Caffeine-style): near-optimal hit
ratio, scan-resistant, adapts through aging, small memory overhead. (c) Popularity drifts: LRU or ARC (adaptive), or LFU with decay; pure LFU keeps yesterday's head. The honest answer: replay your trace with
`sdm sim cache`, because no policy wins on every trace.
</details>

**Q22. Define a metastable failure in a caching context and how you get out of it.**

<details><summary>Answer</summary>

A trigger (cache flush, restart, brief overload) raises the miss rate; backend latency rises under the extra load; requests time out before they can refill the cache, so the hit ratio stays low and the
backend stays overloaded even after the trigger has gone: the system sustains its own failure. Prevention: bounded origin concurrency with shedding, serve-stale, timeouts shorter than the origin p99 so that fills complete,
admission control, request coalescing, gradual warmup. Recovery: shed load (reduce traffic, return 503 early) until the cache refills, then ramp back.
</details>

**Q23. What distinguishes true write-through from "the app writes the DB and then the cache"?**

<details><summary>Answer</summary>

In true write-through one component accepts the write and synchronously persists it to both the cache and the database in a serialised way. When the application issues two separate writes, it is a **dual write**:
vulnerable to a crash between the two (race E) and to interleavings between concurrent writers (race C). Most "write-through" systems built on Redis are dual writes.
</details>

**Q24. A price-list update touches 5 million products. How do you invalidate the cache without causing a self-inflicted stampede?**

<details><summary>Answer</summary>

Deleting 5M keys is O(n) on Redis's single thread and makes every key miss at once. Use namespace versioning: keys include a version (`catalog:v9:product:42`); bump the version once (O(1)), readers
move to new keys and take misses at their natural arrival rate, which you then limit with singleflight, bounded origin concurrency and serve-stale from the previous namespace for a short period. Old keys age out by TTL or eviction. The version number itself is
stored in a small key that each instance caches for a second or two.
</details>

---

## Part 2: Interview-style prompts

Time-box each to 35-45 minutes, speaking aloud or writing a one-page answer with diagrams. Use `templates/design-doc.md`
headings if you want structure.

**Prompt 1: Catalog API under a flash sale.** "Our catalog read API serves 20,000 requests/s on average and 80,000 during a flash sale on 50 products. The database is Postgres and can
sustain 6,000 point reads/s. Design the caching layer."

<details><summary>What a strong answer covers (checklist)</summary>

* Clarifies: freshness bound (stale price tolerated for how long), read/write ratio, catalog size, document size, per-user variation (no shared caching if personalised), SLO.
* Numbers: needed hit ratio at average and at peak (`1 - 6,000/20,000 = 70%` minimum; with 50% headroom 85%; at 80k with the flash keys hot, miss stream governs), keyspace and Zipf assumption, memory estimate with overhead and
  fragmentation, Redis ops/s per shard, hot-key analysis for 50 products taking most of 80k rps (more than one shard can handle: L1 plus key replication).
* Layers: CDN or micro-cache for public product JSON (`s-maxage`, `stale-while-revalidate`), L1 for hot SKUs, Redis L2, cache-aside, versioned fills, TTL with jitter, singleflight plus early refresh, negative caching.
* Failure: Redis down (breaker, short timeout, bounded database concurrency, serve stale, shed), cold start, avalanche, penetration, replication lag fill.
* Consistency: writes, race B/D/E, outbox or CDC, staleness bound stated as "eventually consistent within T", not "consistent".
* Validation: load test with a replayed trace including the spike; failure drills; metrics list.
</details>

**Prompt 2: "Users see old prices for hours."** "After a deploy, some users report seeing stale prices for hours. We use Redis cache-aside with delete-on-write and a 6-hour TTL. How do you investigate and fix it?"

<details><summary>What a strong answer covers (checklist)</summary>

* Reproduce and measure first: compare cache value vs DB value for sampled keys; which keys, since when, correlate with deploys, failovers, replica lag, Redis restarts.
* Hypotheses ranked: lost invalidations (crash between commit and `DEL`, failed `DEL` ignored by the app, failover lost deletes), race B (slow fills), fills from a lagging replica (race D), delete-before-write
  (race A) introduced in the deploy, a derived key not invalidated, an RDB restore that resurrected old keys, a second cache layer (CDN/browser) with long `max-age`.
* Immediate mitigation: flush or shorten TTL for the affected namespace carefully (stampede risk), bump a namespace version.
* Fix: write then delete with retry via outbox or CDC, versioned tombstone fills, fills from the primary, TTL lowered to the business bound (hours is rarely what the business wants), alerting on invalidation failures and on a sampled cache-vs-DB comparator.
* Detects the root cause with evidence, not by guessing; ends with a regression test (the race harness).
</details>

**Prompt 3: "Redis went down and took the site with it."** "Last night a Redis node failed and the whole site returned errors for 20 minutes, although Redis is 'just a cache'. Write the postmortem analysis and the redesign."

<details><summary>What a strong answer covers (checklist)</summary>

* Timeline and mechanism: miss stream jumps from `(1-h) R` to `R`; compute the multiple of database capacity; connection pool exhaustion; timeouts longer than the origin p99; retries amplifying; health checks failing so instances were restarted (cold L1); metastable loop.
* Contributing causes: no cache timeout or a 2 s timeout, no circuit breaker, unbounded database concurrency, no stale fallback, no load shedding, capacity planned for the steady state, not for hit ratio near zero, drills never run.
* Redesign: ladder (25 ms timeout, breaker, semaphore, L1 stale, shed with priorities), capacity plan for the miss stream at the worst plausible hit ratio, slow start on return, persistence and replicas as a mitigation with caveats, runbook, game-day.
* Action items with owners and a measurable acceptance test (fault injection at 2x load: error rate and p99 targets).
* Blameless tone.
</details>

**Prompt 4: Sizing and policy for a large dataset.** "We have 2 TB of product and media metadata, 600 GB of it hot in a week, 1.5 KB average values, 200,000 reads/s peak, and a 5 ms p99 target. How big a cache, which policy, how many nodes?"

<details><summary>What a strong answer covers (checklist)</summary>

* Asks for the access distribution; proposes measuring on a trace (hit-ratio curve with a simulator) rather than assuming; states a Zipf assumption and shows the sensitivity.
* Converts to entries and bytes with overhead and fragmentation (about 100 B per entry plus allocator rounding, 1.3x fragmentation, `maxmemory` at most 70% of RAM when persistence/replication is in play); for example for 1.5 KB values,
  about `0.6 TB / 1.5 KB = 400M` entries if all hot data is cached (cost: enormous RAM), vs the knee of the curve (cache the top 10% for a given hit ratio) and what the backend must absorb at that ratio.
* Throughput: 200,000 reads/s versus about 100k ops/s per Redis shard means at least several shards for CPU headroom; connection and bandwidth (200k x 1.5 KB = 300 MB/s) considerations; hot-key handling.
* Policy: justifies LFU or TinyLFU for stable skew, LRU/ARC if drifting, scan resistance; discusses admission and size-aware policy for variable object sizes.
* Layers: L1 for the hottest keys; SSD-backed tier for the warm part; the p99 5 ms constraint and what hit ratio is needed (`q = 1 - 0.01/(1-h)` applied to the miss path).
* Operations: sharding (consistent hashing/cluster), failure of a shard (percentage of the keyspace cold), warmup, cost comparison against scaling the database.
</details>

### Scoring rubric

Score each prompt on five dimensions, 0-4 points each (maximum 20 per prompt). Use a timer; do not give yourself credit for things you only thought of afterwards.

| Dimension | 0 | 1 | 2 | 3 | 4 |
|---|---|---|---|---|---|
| **Requirements and numbers** | None | Mentions scale without computing | Some estimates, units missing or wrong | Correct estimates for load, hit ratio, memory; states assumptions | Derives hit ratio needed from backend capacity, sizing with overhead, sensitivity ("if skew is 0.8 not 1.0 then...") |
| **Mechanisms and correctness** | Wrong mechanisms | "Add Redis", one pattern | Correct cache-aside, TTL, invalidation, misses the races | Names and explains stampede, penetration, hot key, consistency races with fixes | Chooses mechanisms per requirement, explains why alternatives fail (for example why update-on-write races, why singleflight is per-process) |
| **Failure modes and degradation** | Not discussed | Only "cache down" | Discusses cold start or Redis failure, no quantification | Quantifies the miss stream, names the protection ladder | Includes slow-not-dead, metastable failure, recovery procedure, how it would be tested (fault injection) |
| **Trade-offs and decisions** | No alternatives | Lists options without criteria | Compares two options qualitatively | Compares with requirements and numbers, picks and states when to revisit | Explicit consistency/latency/cost trade, decision records, knows what would change the design |
| **Communication** | Disorganized | Rambling, jargon | Clear but misses diagrams or summary | Structured, diagram of data flow, states staleness bound precisely | Crisp, checks assumptions, prioritises, calls out open questions and risks |

Interpretation: 0-8 per prompt, review the README sections named in the checklist and redo the labs listed with it; 9-14, solid but missing depth in failure modes
or numbers; 15-18, strong senior-level answer; 19-20, staff-level (you quantified, argued the trade-offs and said how you would test it). Aim for at least 15 on every prompt before
moving on; redo any prompt below 12 after a week.
