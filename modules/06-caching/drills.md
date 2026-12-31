# Module 06 drills: caching

Twenty drills in four groups: estimation (1-9), diagrams to redraw from memory (10-12), failure walkthroughs
(13-17) and reasoning (18-20). Do each on paper first, with units, then open the answer. All numbers were recomputed
for this file; where an answer uses the Zipf approximation `hit(C) = (ln C + 0.5772) / (ln N + 0.5772)` for s = 1.0
(README section 3) it says so. Use `sdm sim cache` or the labs to check any of them against measurement.

Conventions: `h` is hit ratio, `c` the cost of a hit, `m` the cost of a miss including the failed lookup,
`R` the request rate.

---

## Part A: Estimation

### Drill 1: From hit ratio to latency and backend load

A product API reads Redis (0.4 ms per round trip). A miss pays the failed Redis lookup, then a 12 ms database
read (so `m = 12.4 ms`). Traffic is 15,000 req/s. (a) What are the mean latency and the database load at `h = 0.92`?
(b) The same at `h = 0.98`. (c) How many times less database load is (b) than (a)?

<details><summary>Answer</summary>

(a) Mean = `0.92 x 0.4 + 0.08 x 12.4 = 0.368 + 0.992 = 1.36 ms`. Database load = `0.08 x 15,000 = 1,200 req/s`.

(b) Mean = `0.98 x 0.4 + 0.02 x 12.4 = 0.392 + 0.248 = 0.64 ms`. Database load = `0.02 x 15,000 = 300 req/s`.

(c) `1,200 / 300 = 4x` less load for six points of hit ratio, while the mean latency falls only 2.1x
(1.36 to 0.64 ms). Lesson: hit ratio gains pay off most in backend load, because load scales with the miss rate `(1 - h)`,
which here went from 8% to 2%.
</details>

### Drill 2: The minimum hit ratio the database can survive

The database sustains 4,000 point reads/s at saturation. Peak traffic is 25,000 req/s. (a) What is the minimum hit
ratio so the database is not over capacity? (b) What hit ratio keeps it at 70% utilization? (c) What happens at
cold start (`h` near 0)?

<details><summary>Answer</summary>

(a) Allowed miss rate = `4,000 / 25,000 = 16%`, so `h >= 84%`.

(b) 70% utilization = 2,800 reads/s, miss rate `2,800 / 25,000 = 11.2%`, so `h >= 88.8%`.

(c) At `h = 0` the database sees 25,000 req/s, `25,000 / 4,000 = 6.25x` its capacity (625% load). Without admission control
the queue grows at 21,000 req/s and every request times out. The cache is load-bearing: it must be capacity-planned for
its **worst plausible hit ratio**, not its average.
</details>

### Drill 3: The p99 of a cached endpoint

At `h = 0.93`, which percentile of the *miss path* is the system's p99? Then do it for `h = 0.995`. What do you
conclude about "p99 under 20 ms" when the miss path has p50 = 12 ms and p90 = 30 ms?

<details><summary>Answer</summary>

Use the mixture rule from README section 4: if `1 - h > 0.01`, the system p99 is the miss-path quantile
`q = 1 - 0.01 / (1 - h)`.

* `h = 0.93`: `q = 1 - 0.01 / 0.07 = 0.857`, the **85.7th percentile of the miss path**. With p50 = 12 ms and p90 = 30 ms
  the 85.7th percentile is between them (about `12 + 0.45 x 35.7 = 28 ms` by linear interpolation of the two points), so the system p99 is about
  28 ms and a 20 ms p99 SLO fails even though 93% of requests take 0.4 ms.
* `h = 0.995`: `1 - h = 0.005 < 0.01`, so the p99 falls inside the hit path (all misses are slower than every hit):
  `0.99 / 0.995 = 0.99497`, the **99.5th percentile of the hit path**. The miss path no longer matters for p99.

Conclusion: to meet a p99 SLO tighter than the miss path, push the miss probability below 1%
(or make misses fast: stale-while-revalidate, coalescing, a faster origin).
</details>

### Drill 4: Fan-out and the all-hit probability

A page needs 12 independent cache lookups. (a) At `h = 0.995` per lookup, what fraction of pages see at least one miss?
(b) At `h = 0.99`? (c) A feed needs 50 lookups at `h = 0.99`: what fraction is all-hit?

<details><summary>Answer</summary>

(a) All-hit = `0.995^12 = 0.9416`; at least one miss = **5.84%**.

(b) `0.99^12 = 0.8864`; at least one miss = **11.4%**.

(c) `0.99^50 = 0.605`: only 60.5% of feeds are all-hit, 39.5% pay at least one miss, and their latency is the
**maximum** over the 50 lookups. The per-lookup hit ratio looks excellent (99%) while the user-visible tail is
governed by the miss path. Measure the per-request all-hit ratio, and use batching (`MGET`/pipeline) and
serve-stale to protect the tail.
</details>

### Drill 5: How big must the cache be for a Zipf workload?

10M keys, Zipf s = 1.0 (use the approximation). (a) Hit ratio of a perfect static cache of 500,000 keys? (b) Of 50,000
keys? (c) How many keys for 95%? (d) What does each 10x of capacity buy?

<details><summary>Answer</summary>

`ln(10,000,000) = 16.1181`, denominator `16.1181 + 0.5772 = 16.6953`.

(a) `C = 500,000`: `ln C = 13.1224`, `(13.1224 + 0.5772) / 16.6953 = 82.06%`.

(b) `C = 50,000`: `ln C = 10.8198`, `(10.8198 + 0.5772) / 16.6953 = 68.26%`.

(c) Solve `ln C = 0.95 x 16.6953 - 0.5772 = 15.2841`, so `C = e^15.2841 = 4.34 million keys` (43.4% of the keyspace).

(d) 10x capacity adds `ln 10 / 16.6953 = 13.8 points`: 68.3% to 82.1%. Going from 82% to 95% costs
about 9x more keys again. This is the logarithmic diminishing return of README section 3. (A real LRU lands several points
below these static-optimum numbers: see Lab 2.)
</details>

### Drill 6: Redis sizing for a 50M-product catalog

50M products, Zipf s = 1.0, average serialized document 1.2 KB. You want the static-optimum hit ratio of 88% (so
a real LRU lands in the low-to-mid 80s). Allow about 100 bytes of Redis overhead per entry, round the entry to 1,300 B, a
fragmentation factor of 1.3, and `maxmemory` plus fragmentation not above 70% of instance RAM. (a) How many entries?
(b) Data size? (c) Memory with fragmentation, and total RAM? (d) How would you split it?

<details><summary>Answer</summary>

(a) `ln 50,000,000 = 17.7275`; `0.88 x (17.7275 + 0.5772) = 16.108`; `ln C = 16.108 - 0.5772 = 15.531`; `C = e^15.531 = 5.56 million entries`
(11.1% of the catalog).

(b) `5.56M x 1,300 B = 7.23 GB`.

(c) With fragmentation: `7.23 x 1.3 = 9.40 GB` of resident memory; if that must be at most 70% of RAM, total RAM
`9.40 / 0.70 = 13.4 GB`.

(d) 3 shards of about `13.4 / 3 = 4.5 GB` RAM each (about 3.1 GB of `maxmemory` each) gives CPU headroom and a
smaller blast radius per shard loss; one 16 GB node is the simplest alternative but one failure loses the whole cache.
Note the allocator size class: a 1,200 B payload rounds up to a 1,280 B jemalloc class, so measure real bytes per entry
(Lab 8) before trusting the 1,300 B assumption.
</details>

### Drill 7: How a TTL interacts with read rate

A key is read as a Poisson stream at rate `r`. With TTL `T`, a fill is followed on average by `r T` hits before the next
miss, so `h = r T / (r T + 1)`. Compute `h` for (a) `r = 0.5/s`, `T = 30 s`; (b) one read per minute, `T = 30 s`;
(c) one read per 5 minutes, `T = 30 s`. (d) What does this say about the long tail?

<details><summary>Answer</summary>

(a) `r T = 15`, `h = 15 / 16 = 93.75%`.

(b) `r = 1/60`, `r T = 0.5`, `h = 0.5 / 1.5 = 33.3%`.

(c) `r = 1/300`, `r T = 0.1`, `h = 0.1 / 1.1 = 9.1%`.

(d) A TTL only helps keys read more often than about `1 / T`. For a long tail (most keys read rarely) TTL-limited hit ratios are low, and
no cache size fixes it: only a longer TTL (with explicit invalidation), refresh-ahead, or more traffic per key does.
This is why the project's steady-state hit ratio is bounded near 77% at a 300 s TTL on a 1M-key Zipf workload.
</details>

### Drill 8: Stampede size

A hot product receives 1,500 reads/s. The database query takes 120 ms. The connection pool has 40 connections. The key
expires. (a) How many requests miss before the first fill completes? (b) How long does the database stay saturated by
those loads? (c) What does singleflight change if 10 app instances run it?

<details><summary>Answer</summary>

(a) Requests arriving during the load: `1,500 x 0.12 = 180` concurrent loaders (`r x m`).

(b) Total database work `180 x 0.12 s = 21.6 connection-seconds`. With 40 connections that saturates the pool for
`21.6 / 40 = 0.54 s` (the first query completes at 0.12 s and refills the cache, so no more than 180 loads occur;
without a refill the number would keep growing). Every other query waits in that window: tail-latency damage to unrelated endpoints.

(c) In-process singleflight reduces 180 loads to 1 per instance: 10 loads, `10 x 0.12 = 1.2 connection-seconds` (0.03 s of pool
saturation), an 18x reduction. It does not reach 1 because instances do not coordinate: that needs a distributed lock or
lease, or probabilistic early refresh on a hot key.
</details>

### Drill 9: The expiry rate of a bulk load

A warm-up script loads 3,000,000 keys over 30 seconds with TTL 3,600 s. (a) At what rate do keys expire an hour later?
(b) With +/- 10% jitter? (c) By what factor does jitter flatten the peak?

<details><summary>Answer</summary>

(a) Keys were written at `3,000,000 / 30 = 100,000/s`, so they expire at about **100,000 keys/s for 30 s**.

(b) Jitter +/- 10% moves each expiry within `3,600 x [0.9, 1.1] = [3,240, 3,960] s`, a spread of 720 s on top of the 30 s write window:
about 750 s wide. Rate = `3,000,000 / 750 = 4,000 keys/s`.

(c) `100,000 / 4,000 = 25x` flatter. For Redis this also removes the main-thread burst of the active-expiry cycle, and for the
database it removes the near-simultaneous miss storm for the keys that are read soon after expiry.
</details>

---

## Part B: Diagrams to redraw from memory

Draw first, from a blank page, then compare.

### Drill 10: The residual race and its fix

Draw a sequence diagram with a Reader, a Writer, the Database and the Cache showing race B (write-then-delete, the "standard fix"),
and then the same interleaving with versioned tombstones. Label who ends up with which value.

<details><summary>Answer</summary>

Race B (stale value cached until TTL):

```mermaid
sequenceDiagram
    participant R as Reader
    participant W as Writer
    participant D as Database
    participant C as Cache
    R->>C: GET k
    C-->>R: miss
    R->>D: SELECT k
    D-->>R: v1 (version 1)
    W->>D: UPDATE k = v2 (version 2), commit
    W->>C: DEL k
    R->>C: SET k = v1
    Note over C: stale v1 until TTL
```

With versions (compare-and-set fill, tombstone on write):

```mermaid
sequenceDiagram
    participant R as Reader
    participant W as Writer
    participant D as Database
    participant C as Cache
    R->>C: GET k
    C-->>R: miss
    R->>D: SELECT k
    D-->>R: v1, version 1
    W->>D: UPDATE k = v2, version 2, commit
    W->>C: SET k = tombstone(version 2), short TTL
    R->>C: CAS-SET k = (v1, version 1)
    C-->>R: rejected (1 < 2)
    Note over C: next reader misses and fills (v2, version 2)
```

Key points to state: the writer must write the tombstone *with the new version* (a plain `DEL` erases the version
and the stale `SET` wins); the tombstone TTL must exceed the longest plausible fill delay (reader pause between DB read and
cache write); the reader must carry the version it read from the DB.
</details>

### Drill 11: The protected read path

Draw the read path of a catalog service with L1, Redis, singleflight, a circuit breaker and bounded database
concurrency, including every place a request can terminate early or be shed. Mark where `X-Cache` is set.

<details><summary>Answer</summary>

```mermaid
flowchart TD
    A[GET /products/id] --> V{valid id?}
    V -- no --> E400[400, no lookup]
    V -- yes --> L1{L1 hit and fresh?}
    L1 -- yes --> H1[200 X-Cache: hit_l1]
    L1 -- no --> BR{breaker open?}
    BR -- no --> L2{Redis GET, timeout 25 ms}
    L2 -- hit --> H2[200 X-Cache: hit_l2; fill L1]
    L2 -- neg sentinel --> N404[404 X-Cache: negative]
    L2 -- timeout or error --> RECORD[record failure; may open breaker]
    L2 -- miss --> SF
    BR -- yes --> SF
    RECORD --> SF
    SF{singleflight: leader?} -- follower --> WAIT[wait for leader result, bounded]
    SF -- leader --> LIM{origin semaphore available?}
    LIM -- no --> ST{stale entry in L1?}
    ST -- yes --> S200[200 X-Cache: stale]
    ST -- no --> SHED[503 Retry-After: 1, fast]
    LIM -- yes --> DB[(DB query, timeout)]
    DB -- row --> FILL[fill L1 and Redis, jittered TTL] --> M200[200 X-Cache: miss]
    DB -- none --> NEG[cache NOT_FOUND 30 s] --> M404[404]
    DB -- error --> ST
```

Early terminations: invalid id, L1 hit, Redis hit, negative hit. Shed points: the semaphore (503), the loader timeout
(followers receive error or stale). Never cache an error as a miss; never let a failing Redis cost more than its
timeout; `X-Cache` is set at the node where the response is produced.
</details>

### Drill 12: Two tiers, numbers and the "falling" L2 hit ratio

Service with L1 (in-process, 0.0002 ms per hit) and L2 (Redis, 0.5 ms per round trip), database 15 ms. L1 hit ratio is 55%
of requests. Of the 45% L1 misses, 80% hit L2. (a) Mean latency? (b) Fraction of requests reaching the database? (c) Without L1 the same
L2 has a standalone hit ratio of 90%: compare mean latency and DB load. (d) Why did the "L2 hit ratio" fall from 90% to 80%?

<details><summary>Answer</summary>

(a) L1 misses pay the Redis RTT; L2 misses pay the Redis RTT plus 15 ms. Mean = `0.55 x 0.0002 + 0.45 x [0.8 x 0.5 + 0.2 x (0.5 + 15)]`
= `0.00011 + 0.45 x (0.4 + 3.1)` = `0.00011 + 1.575` = **1.575 ms**.

(b) `0.45 x 0.2 = 9%` of requests reach the database (end-to-end hit ratio 91%).

(c) Without L1: mean `0.9 x 0.5 + 0.1 x (0.5 + 15) = 0.45 + 1.55 = 2.0 ms`; database load 10%. So L1 saves 21% of mean
latency, 10% of database load (10% to 9%) and 55% of Redis operations.

(d) The L1 absorbs the hottest keys. What reaches L2 is a harder-to-cache mix (rarer keys), so the conditional L2 hit
ratio falls although the system as a whole improved. Use end-to-end backend load as the metric, not per-tier hit ratio.
</details>

---

## Part C: Failure walkthroughs

### Drill 13: Redis dies at 20,000 req/s

The app serves 20,000 req/s, Redis hit ratio 97%, the database sustains 5,000 reads/s, the app times out requests after 1 s.
Zipf s = 1.0 over 10M keys. (a) Steady database load? (b) Database load right after Redis dies? (c) How soon do clients see timeouts if
nothing protects the database? (d) With an L1 of 2,000 entries and a database limiter at 80% of capacity, what fraction of requests can still succeed?

<details><summary>Answer</summary>

(a) `0.03 x 20,000 = 600 req/s` (12% of capacity).

(b) 20,000 req/s, **4x** the database capacity of 5,000 (and 33x the previous load). The queue grows at `20,000 - 5,000 = 15,000 req/s`.

(c) A request times out when its queueing delay reaches 1 s, i.e. a backlog of `5,000 x 1 s = 5,000` requests, which builds up in
`5,000 / 15,000 = 0.33 s`. Within about a third of a second, requests start timing out, the app holds more and more connections,
and the failure is total (then metastable if retries keep the load up).

(d) L1 of 2,000 entries at Zipf s = 1.0, N = 10M: hit ratio (approximation) `(ln 2000 + 0.5772) / 16.6953 = 49.0%`,
so L1 serves about `0.49 x 20,000 = 9,800 req/s`. The limiter admits `0.8 x 5,000 = 4,000 req/s` to the database. Success =
`9,800 + 4,000 = 13,800 req/s = 69%` of requests; 31% are shed quickly (503 with `Retry-After`) rather than failing slowly. Add serve-stale
(L1 entries past their TTL are acceptable) and a larger L1 to raise it.
</details>

### Drill 14: Redis is slow, not dead

A service handles 5,000 req/s; each request makes one Redis call. Redis starts answering in 150 ms instead of 0.5 ms (a
noisy neighbour, a fork pause, a long Lua script). The app has 256 worker slots and a Redis timeout of 2,000 ms. (a) How many
requests are in flight? (b) What happens? (c) How many with a 20 ms timeout? (d) What else is needed?

<details><summary>Answer</summary>

(a) Little's law: `L = lambda x W = 5,000 x 0.15 = 750` requests in flight, but only 256 slots exist, so the app saturates: new requests queue
or are dropped, and latency to the user grows without bound even though Redis is "up".

(b) Every request waits 150 ms (p50 = 150 ms+), the worker pool is exhausted, `/healthz` (if it shares the pool) may fail, and the
orchestrator may restart instances: now the cache is also cold. The slow dependency took the service down without a single error.

(c) With a 20 ms timeout: in flight at most `5,000 x 0.02 = 100`, within the 256 slots. Each request pays at most 20 ms extra and goes on
to the database (which must then be protected).

(d) A circuit breaker (after a few consecutive timeouts, skip Redis for a few seconds so requests do not even pay the 20 ms), bounded database concurrency, and
serve-stale from L1. Slowness is more dangerous than failure because a failure is fast.
</details>

### Drill 15: One key takes 120,000 reads/s

On a Redis Cluster with 6 primaries, one product key receives 120,000 reads/s; each primary handles about 100,000 simple ops/s.
(a) What does adding shards do? (b) With 4 replicated copies `k#0..k#3`, what load per copy if they land on different shards, and what if two
share a shard? (c) With an L1 on 20 app instances with a 2 s TTL, what is the Redis load for that key? What is the cost?

<details><summary>Answer</summary>

(a) Nothing: a key lives on exactly one slot, hence one primary. 120,000 > 100,000, so that primary saturates (and all other keys on it suffer)
while five primaries idle.

(b) `120,000 / 4 = 30,000 ops/s` per copy on distinct shards (3.3x headroom). If two copies hash to the same shard that shard carries
`2 x 30,000 = 60,000` (still under 100,000, but with less headroom and uneven shards: with a small number of copies, placement is lumpy). Writes now
cost 4 operations and a reader can see an old copy briefly during invalidation.

(c) Each instance fetches the key at most once per TTL: `20 / 2 s = 10 ops/s` for that key, a 12,000x reduction. The cost is staleness of up to 2 s
for that key and N copies in process memory. This is the cheapest and most effective hot-key fix.
</details>

### Drill 16: Restoring a Redis snapshot after a crash

A cache Redis takes an RDB snapshot every hour (at 02:00) and has keys with 1 h TTLs invalidated explicitly (`DEL`) on writes. It crashes at
02:40 and restarts at 02:45 from the 02:00 snapshot. A product price was changed at 02:10 and its cache key was deleted. (a) What do readers see for that product after the restart? (b) Until when? (c) What are three ways to avoid it?

<details><summary>Answer</summary>

(a) The 02:00 snapshot contains the old entry (the `DEL` at 02:10 happened after the snapshot and was not persisted). The restart **resurrects the deleted
entry** with the old price: a stale read, although the invalidation "succeeded".

(b) Until the entry's original expiry (Redis stores expiry as an absolute time): at most 1 h after it was written, up to 03:00 if it was written at 02:00.
Entries whose expiry passed during the downtime are dropped at load. Staleness is bounded by the TTL but can last tens of minutes.

(c) Any of: do not persist a pure cache (accept the cold start and protect the database); flush the keyspace on restart (`FLUSHALL`) when the downtime
or snapshot age exceeds what is acceptable and ramp traffic; restore with shortened TTLs; use versioned entries compared with the DB version on a cheap
check; or use an AOF with `appendfsync everysec` (loses at most about 1 s of deletes), plus a TTL backstop.
</details>

### Drill 17: Write-behind counter and a crash

A view counter uses write-behind: increments go to Redis, and a flusher writes the accumulated total to Postgres every 5 s. The counter receives 2,000
increments/s. (a) Worst-case increments lost on a Redis crash? (b) Database writes per hour for this counter with and without write-behind?
(c) When is that trade acceptable?

<details><summary>Answer</summary>

(a) Up to one flush interval: `2,000 x 5 = 10,000 increments` (an average of about 5,000 for a crash at a random moment), and any increments already
acknowledged but not yet flushed. If the flusher itself fails, the loss grows with the outage.

(b) Without write-behind: `2,000 x 3,600 = 7,200,000` UPDATEs per hour on one row (a hot row, lock contention). With it: `3,600 / 5 = 720` UPDATEs per hour,
a 10,000x reduction (coalescing).

(c) When counts are approximate by nature (views, likes, telemetry) and a few seconds of loss is acceptable, or when the cache is made durable
(replicated log). Not acceptable for money or inventory.
</details>

---

## Part D: Reasoning

### Drill 18: Penetration and the Bloom filter

A bot sends 3,000 req/s for random product ids, all nonexistent. (a) How large must a Bloom filter be for 100M existing ids at a 1% false-positive rate,
and how many hash functions? (b) How many bot requests per second reach the database? (c) For 30M ids at 0.1%? (d) Why does negative caching alone not help?

<details><summary>Answer</summary>

(a) Bits per key `= -ln(0.01) / (ln 2)^2 = 4.605 / 0.4805 = 9.585`. Total `100M x 9.585 = 958.5M bits = 119.8 MB`. Optimal hash count
`k = (m/n) ln 2 = 9.585 x 0.693 = 6.64`, so **7** hash functions (README's "9.6 bits, 7 hashes").

(b) The filter says "maybe present" for 1% of nonexistent ids: `3,000 x 0.01 = 30 req/s` reach the database (a 100x reduction).

(c) Bits per key `= -ln(0.001) / (ln 2)^2 = 6.908 / 0.4805 = 14.38`; total `30M x 14.38 / 8 = 53.9 MB`; `k = 14.38 x 0.693 = 9.97`, so 10 hashes.
Database load `3,000 x 0.001 = 3 req/s`.

(d) Random ids rarely repeat: negative entries are written for ids that are never asked again, so they fill memory (3,000/s x 30 s = 90,000 live
entries) with near-zero hit ratio. Negative caching helps against **repeated** misses (a deleted product still linked from the web), the Bloom filter against **random** ones.
</details>

### Drill 19: When does XFetch refresh?

A hot key is recomputed in `delta = 0.5 s` and read at `r = 400/s`. With `beta = 1`, each reader recomputes early if `now - delta x beta x ln(rand) >= expiry`.
(a) Probability that one reader triggers a refresh 1 s before expiry? 3 s before? (b) About how many seconds before expiry does the first reader trigger?
(c) What is the cost relative to plain TTL?

<details><summary>Answer</summary>

(a) `P(g) = exp(-g / (delta x beta))`: `exp(-1 / 0.5) = exp(-2) = 13.5%` at 1 s; `exp(-3 / 0.5) = exp(-6) = 0.25%` at 3 s.

(b) Readers arrive at rate `r`; the trigger rate at gap `g` is `r e^(-g/delta)`. The expected number of triggers accumulated from far away down to gap `g` is
`r delta e^(-g/delta)`, which reaches 1 at `g = delta x ln(r delta) = 0.5 x ln(200) = 0.5 x 5.298 = 2.65 s` before expiry. So the
refresh usually starts about 2.6 s early (a long refresh or a lower read rate pushes it later; a hotter key pushes it earlier).

(c) One recomputation per cycle, roughly (plus a few duplicates from readers arriving during the 0.5 s recompute: about `r x delta x e^(-g/delta)` more in expectation, which
is about 1 extra at the first trigger point), and the value is replaced about 2.6 s before it would have expired: the entry's useful life is shortened by that
amount. In exchange, no reader waits on a miss.
</details>

### Drill 20: Scans and LRU residence time

An LRU cache holds C = 2,000,000 entries. Normal traffic causes 1,000 insertions/s (misses). A nightly job scans 5,000 distinct products/s with cache population on. (a) LRU
residence time during the scan? (b) Which keys survive? (c) Repeat for a scan at 100,000/s. (d) Cheapest fix?

<details><summary>Answer</summary>

Residence time (the time an unreferenced entry survives) is about `C / insertion rate`.

(a) Rate `1,000 + 5,000 = 6,000/s`: `2,000,000 / 6,000 = 333 s`.

(b) Any key re-referenced at least once per 333 s survives: the hot head (read many times per second) is unaffected. Keys with inter-arrival time above 333 s (warm tail, read every 10+ minutes) are
evicted and miss on their next read. Their share of traffic is small, so the dip is moderate (compare Lab 2: pollution acts like halving the capacity).

(c) Rate `1,000 + 100,000 = 101,000/s`: `2,000,000 / 101,000 = 19.8 s`. Now every key not read at least every 20 seconds is evicted, including warm keys
that are read once a minute, so the hit ratio of the warm tier collapses and the database sees the difference.

(d) Do not populate the cache from the scan (a "bypass" flag), or use a scan-resistant policy (2Q, ARC, TinyLFU admission), or throttle the scan.
</details>
