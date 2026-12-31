# Module 06: Caching

A cache is a bet that the future resembles the recent past, placed to make the slow thing run less often.
Every other module in this curriculum tells you how to scale the slow thing (the database, the service, the
queue). This one is about not calling it at all. It is also the module where the most subtle correctness bugs
in production systems live, because a cache is a second copy of the truth, and two copies of anything diverge.

Companion files (written alongside this lesson): `labs.md` (8 hands-on labs), `project.md` (a caching layer
for a product-catalog API), `drills.md` (estimation and reasoning drills), `review.md` (self-check and
interview prompts).

## 1. Why it matters, and what goes wrong without it

Without a cache, read load on your system of record scales linearly with user traffic. With one, it scales
with the *miss* rate. Concretely, a catalog service serving 20,000 reads/s against a Postgres primary that
can sustain roughly 5,000 simple indexed reads/s per core pool (hardware-dependent; measure with `pgbench`)
needs either 4x the database or a cache with a hit ratio above 75%. At 99% the database sees 200 reads/s and
is nearly idle.

That is the benefit. The cost is paid in four currencies:

1. **Consistency.** Readers can see data older than the last committed write. You must decide how stale, for
   whom, and for how long, and then prove the system honours that bound under concurrency and failure.
2. **Operational coupling.** A system that "only uses the cache for speed" quietly becomes one that cannot
   survive without it. When the cache is flushed, restarted, or partitioned, the database receives 100% of
   traffic that it was sized to receive 5% of. The cache has become load-bearing and you did not capacity-plan
   for its failure.
3. **New failure modes.** Stampedes, avalanches, penetration, hot keys, split-brain between tiers. None exist
   without the cache.
4. **Cost and complexity.** Memory is roughly 10-30x more expensive per GB than SSD (approximate; varies by
   cloud and year), and every cache adds code paths that are rarely exercised in tests.

The staff-level skill is not "put Redis in front of the database." It is knowing the hit-ratio curve of your
workload, the staleness bound your product can tolerate, what happens in the first 90 seconds after the cache
disappears, and which of the five or six standard failure patterns you are exposed to.

Typical production incidents this module teaches you to prevent:

* A popular product's cache entry expires; 3,000 concurrent requests all miss and issue the same 80 ms query;
  the database connection pool saturates; the entire site returns 503 for 40 seconds (stampede).
* A deploy restarts all app servers with empty local caches at once; database CPU goes to 100% (cold start).
* A bulk import sets every key's TTL to exactly 3600 s; at T+1h they all expire in the same second (avalanche).
* A bot requests `/product/-1`, `/product/-2`, ... Every request misses cache and database, bypassing the
  cache entirely (penetration).
* One celebrity SKU receives 40% of reads; the Redis shard owning it hits 100% CPU while the other five idle
  (hot key).
* A price changes from 10 to 12; for the next 6 hours some users still see 10 because of an interleaving
  nobody considered (race).

## 2. Mental model

Think of a cache as a **bounded, lossy, possibly-stale function memoizer sitting in front of an expensive
function** `f(key) -> value`. Four decisions define every cache:

| Decision | Question | Options |
|---|---|---|
| Placement | Where does it sit? | client, CDN, reverse proxy, in-process, distributed, DB buffer pool |
| Population | Who fills it, and when? | on miss (lazy) vs ahead of time (eager) |
| Write policy | How do writes interact? | invalidate, update, write-through, write-behind |
| Eviction/expiry | What leaves, and why? | capacity pressure (policy), age (TTL), event (invalidation) |

```mermaid
flowchart LR
    C[Client] -->|1 browser cache| CDN[CDN / edge]
    CDN -->|2| RP[Reverse proxy<br/>nginx / Varnish]
    RP -->|3| APP[App server]
    APP -->|4 in-process L1| L1[(local cache)]
    APP -->|5 network L2| RD[(Redis / Memcached)]
    APP -->|6 miss| DB[(Database)]
    DB --- BP[(buffer pool<br/>page cache)]
```

Every arrow is a place where a request can terminate early. Each layer is closer to the user (lower latency,
smaller blast radius per entry, harder to invalidate) or closer to the data (higher latency, shared across
many clients, easier to invalidate). Roughly: browser cache ~0 ms and impossible to invalidate remotely; CDN
5-50 ms; Redis in the same availability zone 0.2-1 ms (approximate; one round trip on a LAN); in-process 50-500
ns for a hash lookup; Postgres indexed point read 0.3-3 ms warm, 5-20 ms if it goes to SSD, more under queueing.

The golden rule of the mental model: **the cache is never the source of truth.** It can be deleted at any
moment without data loss, and the system must remain correct (slower, but correct) when it is. Any design
where that is false is a database that you are calling a cache.

## 3. Why caches work: locality and Zipf

Caches work because access patterns are far from uniform. Two kinds of locality:

* **Temporal locality:** a key accessed now is likely to be accessed again soon.
* **Spatial locality:** nearby keys are accessed together (cache lines, disk pages, adjacent rows). Application
  caches exploit this less; CPU caches and database page caches exploit it heavily.

The statistical shape that matters for key-value caching is a **power law**. Web object popularity is
approximately Zipf-distributed (Breslau et al., "Web Caching and Zipf-like Distributions", INFOCOM 1999, found
exponents roughly 0.6-0.8 for web proxy traces; Atikoglu et al., "Workload Analysis of a Large-Scale
Key-Value Store", SIGMETRICS 2012, characterised Memcached workloads at Facebook, showing strong skew and
diurnal patterns). The probability of the key with popularity rank k among N keys is

    P(k) = (1 / k^s) / H(N, s),      H(N, s) = sum_{i=1..N} 1 / i^s

where s is the skew exponent. s = 0 is uniform; s around 1 is a typical "popular things are very popular"
workload; s >= 1.2 is extreme (celebrity-dominated).

If the cache holds the C most popular keys (the best a perfect static cache can do), its hit ratio is
H(C, s) / H(N, s). For N = 10 million keys (computed numerically; treat as approximate):

| Cache holds | s = 0.8 | s = 1.0 | s = 1.2 | uniform (s = 0) |
|---|---|---|---|---|
| 1,000 keys (0.01%) | 12.8% | 44.8% | 80.4% | 0.01% |
| 10,000 keys (0.1%) | 22.4% | 58.6% | 89.0% | 0.1% |
| 100,000 keys (1%) | 37.6% | 72.4% | 94.4% | 1% |
| 1,000,000 keys (10%) | 61.7% | 86.2% | 97.8% | 10% |

Three lessons from this table, each of which should change how you design:

1. **Skew is the product, not the cache.** Caching 1% of keys yields 72% hits at s = 1.0 and 1% hits on a
   uniform workload. Measure the skew of *your* trace before choosing a size or deciding to cache at all.
   If your workload is uniform over a large keyspace (say, random lookups across 1 billion user records),
   a cache is nearly useless and you should scale the storage instead.
2. **Diminishing returns are logarithmic for s near 1.** For s = 1, hit ratio is approximately
   (ln C + 0.577) / (ln N + 0.577). Each 10x of memory buys a roughly constant increment (about 14 points
   in the table above). Going from 72% to 86% costs 10x the memory; going from 86% to 95% costs about 100x.
3. **The head is tiny and extremely hot.** At s = 1.2, 1,000 keys serve 80% of traffic. This is wonderful for
   hit ratio and terrible for load balance: those 1,000 keys must live on some shards, and a single key at
   s = 1.2 over N = 10M receives about 1/5.4 = 18% of all requests. See hot keys in section 8.

Real traces are not stationary: popularity drifts (a viral item), has diurnal cycles, and has bursts
(a flash sale). This is why a *dynamic* policy such as LRU can beat the *static* top-C oracle on some
traces, and why you evaluate policies on realistic traces (labs use `sdm gen keys` with `zipf`, `latest`, and
`hotset` distributions) rather than trusting the independent-reference model alone.

**Characteristic-time approximation (useful, not exact).** Under the independent reference model with
request rate lambda and key probabilities p_i, an LRU cache of capacity C behaves like a TTL cache with a
single "characteristic time" T solving `sum_i (1 - exp(-p_i * lambda * T)) = C`, and key i's hit probability
is `1 - exp(-p_i * lambda * T)`. This is Che's approximation; it is surprisingly accurate and lets you
estimate LRU hit ratios from a popularity histogram without simulating. You will compare it to simulation
in the labs.

## 4. Hit-ratio math

Let h be the hit ratio, c the cost (latency) of a hit, m the cost of a miss *including the failed lookup*.

    average latency  =  h * c + (1 - h) * m
    backend load     =  (1 - h) * R              (R = request rate)

Worked example: c = 0.5 ms (Redis round trip), m = 20.5 ms (0.5 ms failed lookup + 20 ms database).

| h | Average latency | Backend load at R = 20,000/s |
|---|---|---|
| 0.50 | 10.5 ms | 10,000/s |
| 0.90 | 2.55 ms | 2,000/s |
| 0.95 | 1.53 ms | 1,000/s |
| 0.99 | 0.70 ms | 200/s |
| 0.999 | 0.52 ms | 20/s |

Observations a staff engineer makes immediately:

* **Provision the backend for the miss rate, not the request rate.** Going from h = 0.99 to 0.98 *doubles*
  database load. A cache that "only" loses one point of hit ratio during a deploy can overload a backend
  sized exactly to the steady-state miss stream. Capacity planning for a cache is capacity planning for
  its worst plausible hit ratio (cold start: h near 0).
* **The average hides the tail.** The end-to-end latency distribution is a mixture of the hit distribution
  (weight h) and the miss distribution (weight 1 - h). The p99 of the mixture is the quantile q of the *miss*
  distribution where `(1 - h) * (1 - q) = 0.01`, i.e. `q = 1 - 0.01 / (1 - h)`, whenever 1 - h > 0.01.
  At h = 0.95, p99 of the system is the **80th percentile of the miss path**. At h = 0.90 it is the 90th
  percentile of the miss path. So the p99 SLO of a cached endpoint with h < 99% is governed by the
  database's p80-p90 under load, not by the cache. Caches improve medians dramatically and p99 only as
  much as they push the miss probability below 1%.
* **Fan-out amplifies misses.** If one page render does N independent cache lookups, the probability all hit
  is h^N. With h = 0.99 and N = 20, only 82% of page loads are all-hit; 18% pay at least one miss, and the page
  latency is the *maximum* over its lookups. This is why mean hit ratio is a poor SLO; measure per-request
  "all hit" ratio and latency at the page level.
* **Miss cost is not constant.** m includes queueing. Under load, m is a function of the backend utilization,
  and the miss rate is a function of the cache state. This coupling is what produces metastable failure: a
  cache loss raises miss rate, which raises backend latency, which makes requests time out before they can
  repopulate the cache, which keeps the hit ratio low even after the original trigger is gone. The system
  stays down until load is shed. (Bronson et al., "Metastable Failures in Distributed Systems", HotOS 2021,
  names this class.)
* **Negative caching and error caching count.** If misses on nonexistent keys are not cached, they count
  against h but can never become hits; see penetration in section 8.

Also track the **byte hit ratio** vs the **request hit ratio**: a CDN that caches many small objects but
misses on a few huge ones can have a 95% request hit ratio and a 60% byte hit ratio, and the origin
egress bill follows the latter.

## 5. Where to cache

| Layer | Typical latency saved | Capacity | Invalidation | Shared between users? | Best for | Danger |
|---|---|---|---|---|---|---|
| Browser / client (HTTP cache, app memory) | entire network RTT (50-300 ms) | MBs-GBs per device | Practically none; rely on `max-age`, `ETag` | No | static assets, immutable versioned URLs, user-private data | cannot recall a bad response; use versioned URLs |
| CDN / edge (Cloudflare, Fastly, CloudFront) | 50-300 ms | TBs | purge API (seconds), surrogate keys / cache tags, TTL | Yes | public, cacheable GETs; images; API GETs with `s-maxage` | caching a personalised response and serving it to others (`Vary`, cookies) |
| Reverse proxy (nginx, Varnish, HAProxy cache) | 5-100 ms | GBs-100s GB (disk too) | purge, TTL, `stale-while-revalidate` | Yes (per proxy node) | request collapsing in front of origin; micro-caching (1-5 s) | per-node divergence; purge must hit all nodes |
| App in-process (L1) | a network hop (~0.3-1 ms) | MBs-low GBs (competes with heap) | hard across instances; TTL or pub/sub | No (per instance) | tiny, hot, near-immutable data: config, feature flags, hot keys | N copies disagree; GC pressure; cold on every deploy |
| Distributed (Redis, Memcached) (L2) | a DB query (1-50+ ms) | 10s-100s GB per cluster | explicit delete/update, TTL | Yes | the default for shared, expensive reads | network hop on every access; a new SPOF; serialization cost |
| DB buffer pool / OS page cache | disk reads (0.1-10 ms) | most of RAM | automatic | Yes | everything the DB reads | invisible until it is cold; `shared_buffers` + OS cache double buffering |
| Materialized view / precomputed table | whole query cost | disk | refresh policy | Yes | expensive aggregates | staleness window equals refresh interval |

Notes:

* **HTTP caching semantics are a precise standard** (RFC 9111, formerly 7234). `Cache-Control: max-age=N`
  governs all caches, `s-maxage=N` only shared caches (CDN/proxy), `private` forbids shared caches,
  `no-store` forbids storing, and `no-cache` means "store but revalidate before use." (A common confusion:
  `no-cache` does not mean "do not cache.") Revalidation uses `ETag`/`If-None-Match` and returns `304 Not
  Modified` with no body. RFC 5861 adds `stale-while-revalidate` and `stale-if-error`, which are the HTTP
  forms of two techniques covered in section 8. `Vary` tells caches which request headers form part of the
  key; `Vary: Cookie` effectively disables shared caching, and a missing `Vary: Accept-Encoding` or
  `Authorization` handling bug is how private data leaks to other users.
* **Request collapsing exists in proxies.** Varnish coalesces concurrent misses for the same object onto one
  backend fetch by default; nginx does it with `proxy_cache_lock on`, and serves stale while updating with
  `proxy_cache_use_stale updating` plus `proxy_cache_background_update on`. A 1-second micro-cache on a
  hot, public endpoint is often the highest-leverage cache you can add: at most one origin request per
  second per node per URL regardless of traffic.
* **The database buffer pool is a cache you already have.** Postgres `shared_buffers` uses a clock-sweep
  algorithm with a small usage counter (maximum 5) per buffer, and also relies on the OS page cache, so the same
  page can be cached twice. If your working set fits in memory, a read is a memory lookup plus parse
  and executor overhead, typically 50-300 microseconds for an indexed point query before network. Always
  measure the database warm before deciding it is too slow; many "we need a cache" decisions are really
  "we need an index" or "we need a larger buffer pool."
* **Application caches pay serialization.** A Redis hit is a network RTT plus decode. Decoding a 2 KB JSON
  document costs on the order of 5-30 microseconds in a fast language, a protobuf or MessagePack payload about
  a third to a half of that (approximate; benchmark your own types). It is small against a 500 microsecond RTT
  but dominates at 100k+ operations per second per core, and the allocator churn shows up as GC pauses in
  managed runtimes.

## 6. Caching patterns

```mermaid
sequenceDiagram
    participant A as App
    participant C as Cache
    participant D as Database
    Note over A,D: Cache-aside (lazy loading)
    A->>C: GET k
    C-->>A: miss
    A->>D: SELECT
    D-->>A: row
    A->>C: SET k row EX ttl
    Note over A,D: Write path
    A->>D: UPDATE
    A->>C: DEL k
```

| Pattern | Read path | Write path | Strengths | Weaknesses | Use when |
|---|---|---|---|---|---|
| **Cache-aside** (lazy) | app checks cache, on miss loads from DB and populates | app writes DB, then invalidates (deletes) the key | simple; cache holds only what is read; cache failure degrades to DB; works with any store | races between fill and invalidate (section 8); first request per key is slow; every app must implement it correctly | the default; read-heavy data with tolerable staleness |
| **Read-through** | app talks only to cache layer, which loads on miss | same as cache-aside or write-through | centralises loading logic; makes request coalescing easy to implement in one place | needs a smart cache layer (library like Caffeine's `LoadingCache`, or a service); the loader becomes critical code | you control a cache library or sidecar; many callers |
| **Write-through** | reads hit cache | app writes cache, and the cache layer synchronously writes DB (or both in one operation) | cache always fresh for written keys; no read-after-write miss | write latency = cache + DB; caches data that may never be read; dual-write atomicity problem if the app does both | read-after-write consistency matters, write rate is modest |
| **Write-behind** (write-back) | reads hit cache | write cache, ack, flush to DB asynchronously in batches | very low write latency; write coalescing (1000 updates to a counter become 1 DB write); absorbs spikes | **data loss if the cache node dies before flush**; ordering and failure handling are hard; DB is stale vs cache | counters, view counts, telemetry, "likes"; loss of a few seconds is acceptable or the cache is durable (WAL/replicated) |
| **Refresh-ahead** | serve cached value; refresh asynchronously before expiry (triggered by access near expiry, or by a scheduler) | n/a | hides miss latency for hot keys; no stampede on expiry | wasted refreshes for keys never read again; needs an access predictor or a hot-key list | small hot set with expensive loads (homepage, rankings) |

Precision about **write-through**: if the *application* writes the DB and then the cache as two separate
steps, that is not write-through, it is a dual write, and it is vulnerable to the interleaving problems below
(and to crash-between-the-two). True write-through delegates both writes to one component that serialises
them. Most systems that say "write-through" with Redis actually mean dual write.

Precision about **why cache-aside deletes instead of updates**: deleting is idempotent and order-insensitive
(two deletes in either order leave the key absent), whereas updating the cache with the new value depends on
the cache applying updates in the same order the database committed them. Section 8 shows the interleaving
where it does not. Deletion also avoids computing a derived value on a write that no reader may ever want.

## 7. Invalidation strategies

"There are only two hard things in computer science: cache invalidation and naming things" (attributed to Phil
Karlton). The difficulty is that the cache does not know when its source changed. Four mechanisms, usually
combined:

| Strategy | Mechanism | Staleness bound | Strengths | Weaknesses |
|---|---|---|---|---|
| **TTL** | each entry expires after a fixed (plus jitter) duration | at most TTL | trivial; self-healing; bounds the damage of any bug in the other mechanisms | staleness up to TTL; synchronised expiry (avalanche); TTL choice is a guess |
| **Explicit / event-driven** | the writer deletes or updates the key after commit; or a pub/sub message triggers it | near zero, if the event is not lost | fresh; targeted | event can be lost, reordered, or race the fill; writers must know every cache key derived from their change |
| **Versioned keys** | key includes a version: `product:42:v17`, or a namespace version `catalog:v9:product:42`; bump the version, old entries are never read and age out | zero for readers that see the new version | no delete needed; no race on stale fill (a stale filler writes to an old key nobody reads); mass invalidation is O(1) by bumping a namespace | must store and read the current version (an extra lookup, itself cacheable with short TTL); garbage left until eviction; memory overhead |
| **Tags / surrogate keys** | each entry is tagged (`brand:7`, `category:12`); invalidating a tag purges all its entries | near zero | invalidate by relation ("all pages containing product 42") | CDN feature (Fastly `Surrogate-Key`, Cloudflare Cache-Tag) or a self-built reverse index (Redis sets) which itself needs maintenance and has its own races |

**Always set a TTL, even with event-driven invalidation.** Events get lost: a worker crashes between commit
and delete, a network blip drops a pub/sub message (Redis pub/sub is fire-and-forget with no replay for
disconnected subscribers), a bug misses a derived key. The TTL is the backstop that converts "stale forever"
into "stale for at most T". A reasonable staff-level rule: *TTL = the maximum staleness the business can
tolerate if every invalidation mechanism failed*, then invalidation reduces the typical staleness to
milliseconds.

**Choosing TTL.** It is a three-way trade: staleness (shorter is better), hit ratio and backend load (longer
is better), and avalanche risk. For a key read at rate r per second, a TTL of T seconds yields at most
1 miss per T seconds, so the hit ratio of that key is about `r*T / (r*T + 1)`. A key read 10 times/s with
TTL 60 s hits 600/601 = 99.8%; a key read once every 5 minutes with TTL 60 s hits 0%. TTL only
helps keys read more often than 1/T. For the long tail, TTL does nothing and capacity-based eviction decides.

**Add jitter.** `ttl = base * (1 + uniform(-0.1, 0.1))` or `base + uniform(0, base * 0.2)`. This spreads
expiry of a bulk-loaded set over a window instead of an instant (section 8, avalanche).

**Mass invalidation** (a price list update touching 5 million products) by deleting keys is O(n) and
produces a self-inflicted stampede. With namespace versioning it is one increment; readers move to new keys
and take cold misses at whatever rate they naturally arrive, which you can then throttle with coalescing and
admission limits.

## 8. The hard problems

### 8.1 Cache stampede (thundering herd, dogpile)

**Mechanism.** A hot key expires or is evicted. Between the first miss and the completion of the fill
(latency m), every request for that key also misses and independently recomputes it. If the key receives r
requests per second and the load takes m seconds, then `r * m` concurrent loads hit the backend. For a hot
product at r = 2,000/s with an 80 ms query: 160 concurrent identical queries, in a burst. If the backend can
only do 50 concurrent queries without degrading, m grows, which widens the window, which admits more
concurrent loaders. This is a positive feedback loop, and it can take down a database from a single key's
expiry.

**Symptoms.** Periodic spikes in backend QPS and p99 at intervals equal to the TTL; database connection pool
exhaustion; identical queries dominating `pg_stat_statements` and `pg_stat_activity` at once; cache hit
ratio dips that coincide with latency spikes; after the spike, everything recovers by itself (unless
metastable).

**Mitigations**, with their trade-offs:

| Technique | How | Strengths | Weaknesses |
|---|---|---|---|
| **Request coalescing / singleflight** (in-process) | concurrent misses for a key in one process share one load; followers wait for the leader | zero extra infra; eliminates in-process duplication entirely | still one load per *process*: with 200 app instances you get 200 loads, not 1; leader failure must wake followers with an error |
| **Distributed lock / lease** | on miss, `SET lock:k token NX PX 5000`; winner loads, others wait/retry or serve stale | one load cluster-wide | extra RTTs on the miss path; lock expiry during a slow load admits a second loader (so make the loader idempotent); a crashed holder blocks others for the lock TTL; clients need a polling/backoff loop |
| **Probabilistic early expiration** (XFetch) | each reader, as expiry approaches, recomputes with a probability that rises as `exp(-(expiry - now)/(delta*beta))` | no locks, no coordination, no stale data served; asymptotically optimal | requires storing the recompute cost delta and expiry in the entry; extra load on hot keys *before* expiry; not helpful for cold keys |
| **Stale-while-revalidate** (serve stale + background refresh) | store with a soft TTL (refresh) and a hard TTL (drop). Past soft TTL, return the stale value immediately and trigger one background refresh | miss latency is hidden entirely; the backend sees one refresh | serves stale by design (bounded by hard TTL); needs the single-refresher guarantee (lock or coalescing) |
| **Refresh-ahead / background warmer** | a scheduler refreshes a known hot set on a timer | zero user-visible misses for the hot set | you must know the hot set; wasted work on keys that cooled |
| **Backend admission control** | the loader path has a bounded concurrency; excess misses get stale data or a fast failure | protects the backend whatever the cause | degrades user experience under load |

The combination used in practice: **in-process singleflight** (cheap, kills most duplication) + a **short
distributed lock or lease** for the hottest keys + **soft/hard TTL with serve-stale** + **jittered TTLs** +
**bounded loader concurrency**. Facebook's Memcached deployment, described in Nishtala et al., "Scaling
Memcache at Facebook" (NSDI 2013), uses *leases*: on a miss the server hands one client a token permitting it
to fill, and rate-limits tokens (one per key per about 10 seconds in their description); other clients are told
to retry shortly or accept slightly stale data. The same lease token is also used to reject a stale
`set` after the key was invalidated, which is the race fix in 8.5. Leases solve both problems with one mechanism.

XFetch (Vattani, Chierichetti, Lowenstein, "Optimal Probabilistic Cache Stampede Prevention", VLDB 2015): with
delta the time the last recomputation took, beta a tuning constant (1.0 is the paper's default), and
`rand` uniform in (0, 1], a reader recomputes early if `now - delta * beta * ln(rand) >= expiry`. The
probability that a given reader triggers recomputation `g` seconds before expiry is `exp(-g / (delta*beta))`,
so expensive entries (large delta) start being refreshed earlier and cheap ones almost at expiry. In the
snippet in section 13.4 with delta = 2 s, the probability is ~0.7% at 10 s before expiry and ~61% at 1 s before.
Across thousands of readers, one of them will almost surely win the race well before expiry.

### 8.2 Cache penetration and negative caching

**Mechanism.** Requests for keys that **do not exist** are never cacheable under naive cache-aside (nothing to
store), so every one reaches the database. This is the cheapest denial-of-service against a cached system:
random IDs, deleted products still linked from search engines, or a buggy client that retries a 404.

**Mitigations.**

* **Negative caching**: store a sentinel ("NOT_FOUND") with a *short* TTL (say 30-60 s, much shorter than
  positive entries, because a row may be created shortly after). Distinguish "not found" from "backend error":
  caching a transient error as "not found" for a minute is a self-inflicted outage.
* **Bloom filter** of existing IDs in front of the cache or database: a negative answer is definite (key
  does not exist, return 404 without touching anything), a positive answer may be a false positive (1% with
  about 9.6 bits per key and 7 hash functions, a standard sizing). For 100M product IDs that is ~120 MB. Needs
  maintenance on insert (inserts only add; deletes require rebuild or a counting variant).
* **Validate input**: IDs have a format and a range. Reject malformed input before any lookup. Per-client rate
  limits (a later module) cover the rest.
* Caveat: a Bloom filter does nothing for *valid-looking but nonexistent* IDs that you did not pre-register;
  negative caching handles those.

### 8.3 Hot keys

**Mechanism.** In a sharded cache (Redis Cluster, Memcached with consistent hashing), a key lives on exactly
one shard. If one key draws a disproportionate fraction of traffic, its shard saturates while others idle,
and adding shards does not help since the key does not split. At 100,000 ops/s on one hot key and a single
Redis thread handling roughly 80,000-150,000 simple ops/s per instance (hardware- and pipeline-dependent;
measure), the shard is the bottleneck.

**Detect.** `redis-cli --hotkeys` (requires an LFU `maxmemory-policy`), `OBJECT FREQ`, `MONITOR` (do not run
in production under load: it halves throughput), per-shard CPU and ops/s skew in your metrics, or sampling in
the client. Per-key request counters in the app, sampled 1-in-1000, find them cheaply.

**Mitigations.**

| Technique | How | Trade-off |
|---|---|---|
| **Local (L1) cache for hot keys** | each app instance caches the hot key for 1-5 s in-process | converts shard load into ~(instances / TTL) requests/s; staleness up to the TTL; the cheapest and most effective fix |
| **Key replication / suffix sharding** | store `k#0..k#R-1` copies; readers choose random replica; writers update/delete all R | spreads load over R shards; writes cost R operations; invalidation must be atomic enough (reader may see old copy on one replica) |
| **Read replicas** | route hot reads to replicas of that shard | replication lag; Redis Cluster replicas need `READONLY`; replicas also saturate for extreme keys |
| **Request collapsing at proxy** | proxy sends one backend request per interval per key | latency; works for HTTP, less so for Redis protocol |
| **Client-side caching with server-assisted invalidation** | Redis 6+ `CLIENT TRACKING` (RESP3) lets the server tell clients to drop keys it changed | automatic invalidation; server memory to track keys; reconnection edge cases |
| **Split the value** | break a mega-object into parts so reads touch fewer bytes | more keys; multi-get needed |

Also watch **big keys**: a 50 MB value or a hash with 5 million fields blocks Redis's single command thread
for tens of milliseconds on each `HGETALL`, `DEL` (use `UNLINK`, which frees asynchronously), or when
serialising. A single big key can create latency spikes for *all* clients of the instance. `redis-cli --bigkeys`
finds them.

### 8.4 Cache avalanche (synchronised expiry, cache loss)

Two related causes:

1. **Synchronised TTL.** A warmup script or bulk load sets 5 million keys with TTL = 3600 s at about the same
   moment. One hour later they all expire together, and the miss rate jumps from 2% to near 100% for a
   moment. Fix: jitter, as above; staggered warmup; serve-stale.
2. **Cache tier loss.** The Redis cluster crashes, is flushed (`FLUSHALL` in the wrong terminal), or loses a
   shard. The database sees the full request stream. If the database cannot take it, the failure is total,
   then metastable (section 4).

Mitigations for (2): replicas and failover (limited: replication is asynchronous so a failover can lose recent
writes and, more importantly for a cache, may leave replicas cold if they were not replicating that data);
**admission control and load shedding in front of the DB** (bound concurrent loads; return errors fast or
stale content from an L1 rather than queueing); a **circuit breaker** around the cache so failing fast
returns to DB with the bounded concurrency rather than waiting on 2-second timeouts; **gradual warmup** on
cold start (ramp traffic to the node/region as the cache fills: weight-based routing from the load balancer);
persistence (RDB snapshot restore avoids the cold start, at the cost of fork latency and the possibility of loading
stale data: after restoring a snapshot taken at T, any invalidation between T and restart is lost; either flush
keys older than the downtime or restore with short TTLs).

**Graceful degradation ladder**, in the order you would add them: (1) cache timeout of 5-50 ms, not seconds;
(2) circuit breaker around the cache; (3) bounded DB concurrency via a semaphore; (4) serve stale from L1 when
the DB is saturated; (5) shed lowest-priority traffic. The project exercises each of these.

### 8.5 Consistency races between database and cache

The core question: after a write commits to the database, can the cache end up holding the old value
**indefinitely** (until TTL)? With cache-aside the answer depends on how you order operations. The
interleavings below are all real; each has been a production bug somewhere.

**Race A: delete-before-write (the common mistake).** Writer deletes the cache key, then updates the DB.

```
Writer W                      Reader R                     DB / Cache
DEL cache[k]                                               cache: -
                              GET cache[k]  -> miss
                              SELECT k -> v1  (old)        DB: v1
UPDATE db SET k = v2                                       DB: v2
                              SET cache[k] = v1                           <- stale, until TTL
```

The window is the entire duration of the DB write transaction, which can be long. Never do this.

**Race B: write-then-delete (the standard fix), residual race.** Writer updates the DB then deletes the key.

```
Reader R                      Writer W                     DB / Cache
GET cache[k] -> miss
SELECT k -> v1 (old)                                       DB: v1
                              UPDATE db SET k = v2         DB: v2
                              DEL cache[k]                 cache: -
SET cache[k] = v1                                                         <- stale, until TTL
```

This requires R's DB read to start before W's commit, but R's cache `SET` to land after W's `DEL`: R must
be paused (GC, network, CPU scheduling, a slow replica read) for longer than W's update plus delete. It is
rare (the window is short) but it happens at scale: at 20,000 reads/s with a fill delay of several
milliseconds, "rare" is "daily". Facebook's NSDI 2013 paper calls out exactly this and uses leases to
prevent it.

**Race C: updating the cache on write instead of deleting.** Two writers.

```
W1: UPDATE db SET k = 1   (commits first)
W2: UPDATE db SET k = 2   (commits second)         DB final: 2
W2: SET cache[k] = 2
W1: SET cache[k] = 1                                cache final: 1   <- wrong, until TTL
```

Cache writes are not ordered with DB commit order unless you serialise them (a per-key lock held across both,
or versions). Hence "delete, don't update."

**Race D: replica lag on fill.** Reader misses, then loads from a *read replica* that has not yet replayed
the write, and caches the old value *after* the invalidation already happened. The invalidation was
correct and the stale fill came afterwards, with a source that was legitimately stale. Fix: fills read from the
primary (or from a replica known to be past the writer's LSN); or add a short grace period during which a
recently-invalidated key is not refilled from a replica.

**Race E: lost invalidation.** The DB commit succeeds; the process crashes (or the network fails) before `DEL`.
No retry exists. The cache is stale until TTL. This is the dual-write problem: two systems cannot be
atomically updated by an application without a protocol.

**Fixes, in increasing strength:**

1. **TTL as bound.** Accepts races B, D, E but caps the damage. Mandatory baseline.
2. **Delayed double delete.** After the DB commit, delete immediately, then delete again after a delay
   (for example 500 ms, longer than the longest plausible fill). Closes race B and many race D windows but is
   heuristic: the delay is a guess, and it adds load. It is a mitigation, not a proof.
3. **Versioned writes (compare-and-set fill).** Each DB row carries a monotonically increasing version
   (a `version` column or the row's update LSN/timestamp). The cache stores `(version, value)`. Fill only
   succeeds if the existing cache version is lower or absent, executed atomically with a Redis Lua script:

   ```lua
   -- KEYS[1] = cache key, ARGV[1] = new version, ARGV[2] = payload, ARGV[3] = ttl seconds
   local cur = redis.call('HGET', KEYS[1], 'v')
   if (not cur) or tonumber(cur) < tonumber(ARGV[1]) then
     redis.call('HSET', KEYS[1], 'v', ARGV[1], 'd', ARGV[2])
     redis.call('EXPIRE', KEYS[1], ARGV[3])
     return 1
   end
   return 0
   ```

   The subtlety that trips people: if the invalidation is a plain `DEL`, the version is erased, and the stale
   `v1` fill then succeeds (version absent). The fix is for writers to write a **tombstone with the new
   version** (a short TTL, longer than the longest fill delay) instead of deleting. A stale fill with v1 < v2
   is rejected. This closes B and D (if the fill carries the version it read) and C.
4. **Leases** (Facebook memcache). A miss returns a lease token; a `set` carrying a token is rejected if the
   key was deleted (invalidated) since the token was issued. Same effect as versions, implemented in the
   cache server, with no schema changes.
5. **CDC-driven invalidation.** Instead of the application issuing `DEL`, a change-data-capture process tails
   the database's write-ahead log (Postgres logical replication, Debezium over Kafka) and issues the
   invalidations or versioned updates in commit order. This fixes race E (the log is the durable record; the
   consumer retries and resumes from an offset) and makes ordering a property of the log. Costs: a pipeline
   to operate; invalidation latency in tens of milliseconds to seconds; the consumer lag is now a metric you
   must alert on. It still does not remove race B alone; combine with versions (the consumer writes the
   version from the log, so ordering is total).
6. **Transactional outbox.** Write the invalidation intent to an `outbox` table in the same DB transaction as
   the data change; a relay reads the outbox and deletes the keys, with retries. Gives at-least-once
   invalidation without CDC infrastructure; deletes are idempotent, so duplicates are harmless.

A solid default: **update DB, then delete (or tombstone) via outbox or CDC, jittered TTL as backstop, singleflight
on the fill, and versioned fill for data where staleness is expensive.** What none of these provide is
linearizable reads: between the DB commit and the invalidation, readers see old data. If the product requires
read-your-writes for the *writer*, handle it explicitly (the writer's session bypasses or updates the cache
for its own writes, or reads from the primary for a few seconds after a write).

## 9. Eviction policies

When the cache is full, the policy chooses a victim. The objective is to maximise hit ratio; the constraints
are per-access overhead, metadata memory, scan resistance, and concurrency. The theoretical optimum is
Belady's MIN (evict the key whose next use is farthest in the future; Belady, 1966), which requires knowing
the future but serves as an upper bound you can compute offline on a recorded trace.

| Policy | Evicts | Metadata | Strengths | Weaknesses | Wins when |
|---|---|---|---|---|---|
| **FIFO** | oldest inserted | queue | trivial; no update on hit (lock-free reads) | ignores reuse; poor hit ratio on skewed loads | cheap and workload is nearly uniform; also the basis for CLOCK-family and some modern designs |
| **Random** | random entry | none | zero metadata; no pathological worst case; no update on hit | no learning; average hit ratio | extreme simplicity; Redis samples randomly then picks the best of a sample |
| **LRU** | least recently used | doubly linked list (~16+ bytes/entry plus pointers); update on every hit | adapts to recency; solid on temporal locality | **scan pollution**: one pass over a large range evicts the hot set; list manipulation under lock limits concurrency | default for recency-skewed workloads with no big scans |
| **CLOCK** | approximates LRU: circular buffer with a reference bit; hand sweeps, clears bits, evicts the first with 0 | 1 bit/entry | hit sets a bit, no list manipulation: cheap concurrent reads; Postgres, OS page replacement use variants | slightly worse than LRU; still scan-vulnerable | high-concurrency in-memory structures; OS-level pages |
| **LFU** | least frequently used | counter per entry (Redis: 8-bit logarithmic) | great on stable skew (Zipf): keeps the true head even when interleaved with a scan | slow to adapt: **cache pollution by formerly popular items** unless counters decay; new items start with low count and get evicted immediately | stable popularity; static catalogs |
| **2Q** (Johnson & Shasha, VLDB 1994) | new items enter a small FIFO probation queue (A1in); only items re-referenced after leaving it (tracked in a ghost queue A1out) are promoted to the main LRU (Am) | 3 structures | scan resistance: one-hit wonders die in probation | tuning of queue sizes (~25% probation is typical) | mixed point lookups plus scans |
| **ARC** (Megiddo & Modha, FAST 2003) | two LRU lists (T1 recency, T2 frequency) plus ghost lists (B1, B2); an adaptive parameter p shifts capacity toward whichever ghost list is seeing hits | 4 lists | self-tuning; scan-resistant; no parameters | 2x metadata for ghost entries; patent encumbered (IBM); PostgreSQL briefly used ARC in 8.0, then replaced it because of the patent, ending up with clock-sweep | workloads that shift between recency- and frequency-driven phases |
| **TinyLFU / W-TinyLFU** (Einziger, Friedman, Manes, ACM ToS 2017) | admission filter: a candidate is admitted only if its estimated frequency (count-min sketch, with periodic halving for aging) beats the victim's; W-TinyLFU adds a small LRU "window" for bursts | sketch ~ a few bits per cache slot, a doorkeeper Bloom filter | near-optimal hit ratio across many traces at tiny memory cost; scan resistant; adapts through aging; used in Caffeine (Java) | probabilistic, more complex; sketch width must scale with capacity | in-process caches where hit ratio matters; best general default for L1 today |
| **Redis approximations** | `allkeys-lru`: samples `maxmemory-samples` (default 5) random keys and evicts the oldest-accessed among them | 24-bit clock per key | no global list; cheap | approximate LRU (raise samples to 10 for near-true LRU at more CPU) | what you get in Redis; see section 11 |

How to choose, as decisions rather than a list:

* **Recency-heavy with occasional scans** (e.g., a report job reads every product once a night): LRU will be
  wrecked by the scan; use 2Q, ARC, or TinyLFU, or exclude scan traffic from the cache (do not populate on
  bulk reads, a "cache bypass" flag).
* **Stable Zipf popularity** (a catalog): LFU or TinyLFU approach the static optimum; LRU loses a few points
  to the fact that every one-hit wonder briefly displaces something. The gap is largest when the cache is
  small relative to the working set.
* **Popularity drift** (news, trending): pure LFU is hurt (old head sticks); LRU, ARC, or LFU with decay
  (TinyLFU's halving) adapt.
* **A flash crowd on new items**: items have no frequency history. Strict TinyLFU admission can reject them
  at first; W-TinyLFU's window gives new items a chance. This is the reason the window exists.
* **Everything fits**: the policy does not matter. Spend effort elsewhere.

There is no policy that wins on all traces (a no-free-lunch fact, and a reason you should replay your own
trace). Typical size of the gaps on skewed traces: differences between LRU and the best adaptive policy are
often a few to 15 points of hit ratio at small cache sizes and vanish at large sizes (approximate and
trace-dependent; the lab reproduces it with `sdm sim cache`). At high hit ratios a few points matter a lot:
from the miss-rate view, 90% to 94% is a 40% reduction in backend load.

**TTL is also an eviction mechanism and interacts with capacity.** An entry can leave by TTL, by capacity
eviction, or by explicit delete. A cache that is *always* capacity-constrained has an effective TTL equal to
the LRU residence time, and the TTL you configured is irrelevant for cold keys. Redis has `volatile-*`
policies that only evict keys with a TTL: if your cache keys lack TTLs and the policy is `volatile-lru`, Redis
has nothing to evict and returns `OOM command not allowed` on writes. Use `allkeys-*` for a pure cache.

## 10. Sizing a cache and what memory costs

**Procedure.**

1. Collect or generate a trace (key, size) for a representative window including peaks. Real traces beat models.
2. Simulate your candidate policy at sizes spanning two orders of magnitude to get a **hit-ratio curve**
   (`sdm sim cache --sweep`). Plot hit ratio vs capacity on a log x-axis. Look for the knee: the point after
   which each 2x of memory buys under one point.
3. Choose the smallest size meeting the SLO hit ratio at the *peak working set*, plus margin for growth.
4. Convert entries to bytes with the real overhead, not the payload size.
5. Check the miss stream: backend load at that hit ratio must fit the backend's capacity with the cache
   cold-ish (say h at 50% of target). Otherwise add backend capacity or protections.

**Worked example.** Catalog with 10M products, average value 2 KB serialized, Zipf s = 1.0. Requirement:
hit ratio >= 85%. From the table in section 3, caching the top 1M keys (10%) gives ~86% for a perfect cache;
a real LRU is a few points lower, so plan 1.5M keys or accept 82-84%. Payload: 1.5M x 2 KB = 3 GB. Redis
overhead per entry: dictionary entry, key string, value object header, expiry entry: on the order of 60-120
bytes per small key (approximate; check `MEMORY USAGE key` and `INFO memory`), so 1.5M x ~100 B = 150 MB.
Allocator fragmentation: `mem_fragmentation_ratio` of 1.1-1.5 is common. Round to ~4.5 GB with 1.3x
fragmentation margin. If the instance persists (RDB fork), copy-on-write can add up to the size of the
dataset in the worst case under heavy writes, so leave memory headroom (a common rule: `maxmemory` at no more than
60-75% of instance RAM when persistence or replication buffers are in play). Then decide how to split: one 8 GB
node, or 3 shards of 2-3 GB each (for CPU headroom and smaller failure blast radius).

**Reducing memory.**

* Compact serialization (MessagePack/Protobuf over JSON: typically 30-50% smaller); compression (LZ4/zstd for
  values over 1 KB, trading CPU).
* Cache the **projection** you serve, not the whole row; cache the rendered fragment rather than ten tables.
* Redis small-hash encodings (`listpack`, formerly `ziplist`): a hash with few small fields is stored compactly,
  so one hash with 20 fields can use far less memory than 20 top-level keys. This is why per-object hashes
  beat per-field keys. Thresholds are `hash-max-listpack-entries` / `hash-max-listpack-value`.
* Shorter keys. At 100M keys, 40 bytes vs 20 bytes of key is 2 GB.
* Evict by size-aware policies: a 1 MB value costs as much as 500 2 KB values. Plain LRU/LFU are
  size-oblivious; for variable-size workloads, size-aware admission (reject objects over a threshold, or
  GDSF-style) can improve byte or request hit ratio substantially.

## 11. Redis and Memcached

**Redis architecture facts you need:**

* **Single-threaded command execution** for the data path. (I/O threads, from Redis 6, parallelise network
  read/write and parsing only; commands still execute on one thread.) Consequence: one slow command blocks
  everyone: `KEYS *`, `SMEMBERS` on a million-element set, a big `DEL`, a slow Lua script. Latency monitoring
  (`LATENCY DOCTOR`, `SLOWLOG`) is essential.
* **Data structures**: strings (also integers, bitmaps), lists, hashes, sets, sorted sets, streams, HyperLogLog,
  geospatial indexes. Cache-relevant uses: strings for serialized objects; hashes for field-wise partial reads
  and updates; sorted sets for leaderboards and time-windowed top-N; sets for tag indexes; `INCR` for counters
  and rate limits; Lua/`EVAL` or functions for atomic compare-and-set; `SET key v NX PX ms` for locks and
  leases; `MGET`/pipelining to amortise RTT. Pipelining 100 commands turns 100 x 0.5 ms into about 0.6 ms.
* **Expiry**: lazy (checked on access) plus an active cycle that samples keys with TTLs and deletes the expired
  ones, repeating if a large fraction (about a quarter) of the sample was expired. A mass-expiry event
  therefore costs CPU on the main thread, which is yet another reason to jitter TTLs.
* **Eviction** is governed by `maxmemory` and `maxmemory-policy`: `noeviction` (default), `allkeys-lru`,
  `allkeys-lfu`, `allkeys-random`, `volatile-lru`, `volatile-lfu`, `volatile-random`, `volatile-ttl`. Redis
  LRU and LFU are approximations by sampling. LFU uses an 8-bit logarithmic (Morris) counter with
  `lfu-log-factor` (default 10) and `lfu-decay-time` (default 1 minute) so counts decay.
* **Persistence**: *RDB* snapshots (fork, copy-on-write, compact, fast restart, loses data since the last
  snapshot); *AOF* (append-only log; `appendfsync always` fsyncs every write, `everysec` is the default and
  loses at most ~1 s, `no` leaves it to the OS); you can combine both. For a pure cache you often disable
  persistence, trading cold start for latency stability (a fork on a 20 GB heap can stall for tens to hundreds
  of milliseconds depending on page-table size and the environment).
* **Replication** is asynchronous by default (primary acknowledges before replicas receive). `WAIT n timeout`
  blocks until n replicas acknowledge but does not make the system strongly consistent. Replicas do not expire
  keys independently; the primary sends deletions. **Sentinel** monitors and fails over a primary/replica
  group (quorum of sentinels, e.g., 3). A failover promotes a replica that may lack the last few writes,
  including invalidations, which is a consistency hazard for caches that rely on explicit deletes (another reason for TTLs).
* **Cluster**: 16,384 hash slots; slot = CRC16(key) mod 16384; each primary owns a range, with replicas for
  failover. Clients get `MOVED` (permanent redirect after resharding) or `ASK` (during migration) and cache the
  slot map. **Multi-key operations (`MGET`, Lua scripts, transactions) require all keys in one slot**; use hash
  tags (`{product:42}:detail`, `{product:42}:price`: only the part inside braces is hashed) to co-locate related
  keys, at the cost of concentrating load. The cluster survives the loss of a primary if a replica exists
  and a majority of primaries can still agree; it prefers availability on the majority side of a partition
  and can lose acknowledged writes.
* **Client-side caching**: `CLIENT TRACKING` with RESP3 lets the server push invalidations for keys a
  client has read.

**Memcached comparison.**

| | Redis | Memcached |
|---|---|---|
| Data model | rich structures | opaque string values (key up to 250 bytes; default max item 1 MB) |
| Threading | single-threaded execution (+I/O threads) | multi-threaded; scales across cores on one instance |
| Eviction | configurable (LRU/LFU approximations) | LRU per slab class (segmented hot/warm/cold in modern versions) |
| Memory | jemalloc; per-key overhead; fragmentation | slab allocator with fixed-size classes (growth factor 1.25 by default); internal fragmentation per slab class, **slab calcification** if value sizes shift |
| Persistence/replication | RDB/AOF, replication, Sentinel, Cluster | none built in; clients shard (consistent hashing); Facebook-scale deployments use proxy layers such as mcrouter |
| Atomic ops | many (Lua, INCR, CAS via WATCH) | `incr/decr`, `cas` |
| Choose when | you need structures, atomic scripts, persistence option, pub/sub, one tool for several jobs | you need a pure, simple, very high-throughput string cache and want to scale threads with cores |

Memcached's multi-threading means a single large machine can serve a pure get/set workload with fewer nodes;
Redis typically needs more shards for the same aggregate throughput. In practice the deciding factor is
usually the feature set and operational familiarity; both do 100k+ ops/s per node for small values.

## 12. Multi-tier caches, warmup, and local invalidation

**L1 + L2.** A two-tier cache (in-process L1, Redis L2) divides latency into three bands: ~100 ns (L1 hit),
~0.5 ms (L2 hit), ~20 ms (database). Combined hit ratio of independent tiers is not the product; the L1 only
sees what it admits, and the L2 sees only L1 misses, so the L2 hit ratio *conditional on an L1 miss* is lower
than its standalone ratio (the hot head is absorbed by L1). Expect "L2 hit ratio drops when you add L1" and do
not interpret it as a regression; the right metric is end-to-end backend load.

**Local-cache invalidation across instances.** If N instances each keep L1 copies, a write must reach all:

| Mechanism | Staleness | Cost | Failure mode |
|---|---|---|---|
| Short TTL only (1-5 s) | up to TTL | none | acceptable for many reads; no cleverness |
| Pub/Sub broadcast (Redis `PUBLISH`, Kafka topic, NATS) | typically ms | one message per write fans out to N subscribers | lost messages on disconnect (Redis pub/sub has no replay) |
| Versioned key in L2 | one L2 round trip to check | L1 hit costs a version check (cheap `GET` on a small key, or a per-batch check) | adds an RTT, reducing L1's benefit; mitigated by checking at most every X ms |
| Redis `CLIENT TRACKING` | server-pushed, ms | server tracking memory | reconnect: flush the whole L1 on reconnect because invalidations may have been missed |
| Event stream (CDC) consumed by every instance | ms to seconds | each instance a consumer | consumer lag = staleness |

Combine pub/sub for speed with a short TTL as a backstop, and **flush the L1 on any subscription reconnect**
since you cannot know what you missed.

**Cold start and warmup.** A fresh instance (deploy, autoscale, failover, region failover) has h = 0, so
the backend must absorb a miss storm precisely when you are doing something risky. Techniques: (1) rolling
deploys that replace a fraction at a time so the L2 stays warm (L2 survives app restarts; L1 does not); (2)
**ramped traffic** (load balancer slow-start: HAProxy's `slowstart` parameter, which linearly raises a
server's weight after it comes up; Envoy has slow-start for the same purpose); (3) **preloading** the known
hot set from a query (`top 10,000 products by views last hour`) or from a recent-keys log before taking
traffic; (4) shadow reads from a replica of the production traffic stream; (5) persisted L2 snapshot (with the
staleness caveats of section 8.4). Warmup that loads 5M keys must use jittered TTLs and a rate limit to avoid
the avalanche and to avoid DDOSing your own database.

## 13. Rust examples

All snippets are std-only, compile with `rustc --edition 2024`, and include a `main` that asserts
the behaviour. They show mechanisms, not production libraries (no sharding, no metrics, no eviction hooks).

### 13.1 LRU: hash map plus arena-allocated doubly linked list

A pointer-based linked list in Rust fights the borrow checker; the idiom is an arena (`Vec`) with indices as
links. `get` and `put` are O(1) expected. The structure is not thread-safe; a concurrent cache shards it (N
independent LRUs by key hash, each behind its own `Mutex`) or uses CLOCK/sampling to avoid mutating on read.

```rust
use std::collections::HashMap;
use std::hash::Hash;

const NIL: usize = usize::MAX;

struct Node<K, V> {
    key: K,
    val: V,
    prev: usize,
    next: usize,
}

/// O(1) get/put LRU. Nodes live in a Vec (arena); links are indices.
pub struct Lru<K, V> {
    map: HashMap<K, usize>,
    nodes: Vec<Node<K, V>>,
    head: usize, // most recently used
    tail: usize, // least recently used
    cap: usize,
}

impl<K: Hash + Eq + Clone, V> Lru<K, V> {
    pub fn new(cap: usize) -> Self {
        assert!(cap > 0);
        Lru { map: HashMap::with_capacity(cap), nodes: Vec::with_capacity(cap),
              head: NIL, tail: NIL, cap }
    }

    fn unlink(&mut self, i: usize) {
        let (p, n) = (self.nodes[i].prev, self.nodes[i].next);
        if p != NIL { self.nodes[p].next = n } else { self.head = n }
        if n != NIL { self.nodes[n].prev = p } else { self.tail = p }
    }

    fn push_front(&mut self, i: usize) {
        self.nodes[i].prev = NIL;
        self.nodes[i].next = self.head;
        if self.head != NIL { self.nodes[self.head].prev = i }
        self.head = i;
        if self.tail == NIL { self.tail = i }
    }

    pub fn get(&mut self, k: &K) -> Option<&V> {
        let i = *self.map.get(k)?;
        self.unlink(i);
        self.push_front(i);
        Some(&self.nodes[i].val)
    }

    /// Returns the evicted (key, value) if the cache was full.
    pub fn put(&mut self, k: K, v: V) -> Option<(K, V)> {
        if let Some(&i) = self.map.get(&k) {
            self.nodes[i].val = v;
            self.unlink(i);
            self.push_front(i);
            return None;
        }
        if self.map.len() == self.cap {
            // Full: recycle the tail slot in place.
            let t = self.tail;
            self.unlink(t);
            self.map.remove(&self.nodes[t].key);
            let fresh = Node { key: k.clone(), val: v, prev: NIL, next: NIL };
            let old = std::mem::replace(&mut self.nodes[t], fresh);
            self.map.insert(k, t);
            self.push_front(t);
            return Some((old.key, old.val));
        }
        self.nodes.push(Node { key: k.clone(), val: v, prev: NIL, next: NIL });
        let i = self.nodes.len() - 1;
        self.map.insert(k, i);
        self.push_front(i);
        None
    }
}

fn main() {
    let mut c = Lru::new(2);
    c.put("a", 1);
    c.put("b", 2);
    assert_eq!(c.get(&"a"), Some(&1)); // a is now MRU
    let ev = c.put("c", 3);            // evicts b
    assert_eq!(ev, Some(("b", 2)));
    assert!(c.get(&"b").is_none());
    println!("ok");
}
```

Memory per entry here is the `HashMap` slot plus the node (two `usize` links plus key and value, with the key
stored twice since it is cloned into both structures; an index-based key (storing `K` once in the node and
using a raw-entry or hash-of-key map) removes that duplicate and is what production implementations do).

### 13.2 Singleflight: coalesce concurrent loads of one key

The leader executes the loader; followers block on a condition variable and receive a clone of the result.
The in-flight entry is removed after publishing, so a later call after completion triggers a new load. The
`main` launches 32 threads on one key and observes 1 load. Production considerations omitted here: a panic or
error in the leader must wake followers (propagate the error or let one retry), and the wait should have a
timeout so one slow loader cannot hold every request thread.

```rust
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

type Slot<V> = Arc<(Mutex<Option<V>>, Condvar)>;

/// Coalesces concurrent loads of the same key into one execution.
pub struct SingleFlight<V: Clone> {
    inflight: Mutex<HashMap<String, Slot<V>>>,
}

impl<V: Clone> SingleFlight<V> {
    pub fn new() -> Self { Self { inflight: Mutex::new(HashMap::new()) } }

    pub fn call(&self, key: &str, load: impl FnOnce() -> V) -> V {
        let (slot, leader) = {
            let mut m = self.inflight.lock().unwrap();
            match m.get(key) {
                Some(s) => (Arc::clone(s), false),
                None => {
                    let s: Slot<V> = Arc::new((Mutex::new(None), Condvar::new()));
                    m.insert(key.to_string(), Arc::clone(&s));
                    (s, true)
                }
            }
        };
        if leader {
            let v = load();
            // Publish the result, then remove the entry so later calls reload.
            *slot.0.lock().unwrap() = Some(v.clone());
            slot.1.notify_all();
            self.inflight.lock().unwrap().remove(key);
            v
        } else {
            let mut g = slot.0.lock().unwrap();
            while g.is_none() { g = slot.1.wait(g).unwrap(); }
            g.clone().unwrap()
        }
    }
}

fn main() {
    let sf = Arc::new(SingleFlight::<u64>::new());
    let loads = Arc::new(AtomicUsize::new(0));
    let hs: Vec<_> = (0..32).map(|_| {
        let (sf, loads) = (Arc::clone(&sf), Arc::clone(&loads));
        thread::spawn(move || sf.call("product:42", || {
            loads.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(200)); // slow DB query
            42
        }))
    }).collect();
    for h in hs { assert_eq!(h.join().unwrap(), 42); }
    println!("loads = {}", loads.load(Ordering::SeqCst));
    assert!(loads.load(Ordering::SeqCst) < 32);
}
```

### 13.3 TinyLFU-style admission with a count-min sketch

The sketch estimates each key's frequency in a few bytes by hashing into `depth` rows of `width` counters,
incrementing one counter per row, and taking the **minimum** across rows on read (collisions only inflate, so
the minimum is the tightest overestimate). Periodic halving ages old popularity so the filter tracks drift.
The admission rule compares the candidate (the key we just missed on) to the eviction victim chosen by LRU:
a one-hit wonder never displaces an established key. Real implementations use 4-bit counters, a
"doorkeeper" Bloom filter to absorb first sightings, and fast mixing hash functions rather than `DefaultHasher`
(SipHash, slow here, but fine to show the algorithm). Sizing rule: width around the cache capacity (in
entries), 4 rows, and a sample size of about 10x capacity before halving.

```rust
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// 4-bit saturating counters would be tighter; u8 keeps the code short.
pub struct CountMin {
    rows: Vec<Vec<u8>>,
    width: usize,
    added: u64,
    sample: u64, // after this many increments, halve everything (aging)
}

impl CountMin {
    pub fn new(width: usize, depth: usize, sample: u64) -> Self {
        Self { rows: vec![vec![0; width]; depth], width, added: 0, sample }
    }
    fn idx<K: Hash>(&self, k: &K, row: usize) -> usize {
        let mut h = DefaultHasher::new();
        (row as u64).hash(&mut h);
        k.hash(&mut h);
        (h.finish() as usize) % self.width
    }
    pub fn increment<K: Hash>(&mut self, k: &K) {
        for r in 0..self.rows.len() {
            let i = self.idx(k, r);
            let c = &mut self.rows[r][i];
            *c = c.saturating_add(1);
        }
        self.added += 1;
        if self.added >= self.sample {
            for row in &mut self.rows { for c in row.iter_mut() { *c >>= 1 } }
            self.added /= 2;
        }
    }
    pub fn estimate<K: Hash>(&self, k: &K) -> u8 {
        (0..self.rows.len()).map(|r| self.rows[r][self.idx(k, r)]).min().unwrap()
    }
}

/// TinyLFU admission: a candidate replaces the LRU victim only if it is
/// estimated to be more frequent.
pub fn admit<K: Hash>(sk: &CountMin, candidate: &K, victim: &K) -> bool {
    sk.estimate(candidate) > sk.estimate(victim)
}

fn main() {
    let mut sk = CountMin::new(1024, 4, 10_000);
    for _ in 0..50 { sk.increment(&"hot"); }
    sk.increment(&"scan-1");
    assert!(sk.estimate(&"hot") >= 50);
    assert!(!admit(&sk, &"scan-1", &"hot")); // one-hit wonder rejected
    assert!(admit(&sk, &"hot", &"scan-1"));
    println!("ok");
}
```

### 13.4 Probabilistic early expiration (XFetch)

Pure function plus a deterministic xorshift PRNG so the snippet needs no crates. A real cache entry stores
`(value, expiry, delta)` where `delta` is the measured duration of the last recomputation. The printed
probabilities match `exp(-gap / (delta*beta))`: with `delta = 2 s`, ~0.7% at 10 s before expiry, ~8% at 5 s,
~61% at 1 s.

```rust
/// Tiny xorshift PRNG so the snippet is std-only and deterministic.
struct Rng(u64);
impl Rng {
    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17;
        ((self.0 >> 11) as f64 + 1.0) / ((1u64 << 53) as f64 + 1.0) // in (0,1]
    }
}

/// XFetch (Vattani, Chierichetti, Lowenstein, VLDB 2015).
/// Recompute early if  now - delta*beta*ln(rand) >= expiry.
/// delta = time the last recomputation took (seconds).
fn should_refresh(now: f64, expiry: f64, delta: f64, beta: f64, rng: &mut Rng) -> bool {
    now - delta * beta * rng.next_f64().ln() >= expiry
}

fn main() {
    let mut rng = Rng(0x9E3779B97F4A7C15);
    let (expiry, delta, beta) = (100.0, 2.0, 1.0);
    // 1000 clients arrive spread over the last 10 s before expiry.
    for &t in &[80.0, 90.0, 95.0, 99.0] {
        let n = (0..100_000).filter(|_| should_refresh(t, expiry, delta, beta, &mut rng)).count();
        println!("t={t:>5}: P(refresh) ~ {:.4}", n as f64 / 100_000.0);
    }
    assert!(!should_refresh(0.0, expiry, delta, beta, &mut rng));
    assert!(should_refresh(100.0, expiry, delta, beta, &mut rng));
}
```

## 14. Failure modes at a glance

| Symptom | Likely cause | Check | Mitigation |
|---|---|---|---|
| Latency/QPS spikes at multiples of TTL | stampede on hot keys | duplicate queries in `pg_stat_activity`; per-key miss counters | singleflight, early expiry, serve-stale |
| DB CPU cliff right after deploy/flush/failover | cold cache, avalanche | hit ratio time series | warmup, slow start, load shedding, jitter |
| Hit ratio falls with no change in traffic | working set grew past capacity; TTL too short; key cardinality explosion (a request parameter leaked into the key) | evictions/s, distinct keys/hour, key-pattern sample | resize, normalize keys, cap cardinality |
| Evictions high and hit ratio low | undersized or scan pollution | `evicted_keys`, `keyspace_hits/misses` | size from hit-ratio curve, scan-resistant policy |
| One shard at 100% CPU | hot key, big key | `--hotkeys`, `--bigkeys`, slowlog | L1, key replication, split value |
| Users report stale data for hours | race B/D/E; missing TTL; replica-lag fill | compare cache vs DB for sampled keys | versioned fill, CDC/outbox, TTL |
| Many requests for nonexistent IDs reach DB | penetration | miss-then-not-found ratio | negative caching, Bloom filter, input validation |
| Cache timeouts cascade into app timeouts | no circuit breaker, long cache timeout, retries | app latency by dependency | 10-50 ms timeout, breaker, bounded retries |
| Redis `OOM command not allowed` | `noeviction` or `volatile-*` without TTLs | `INFO memory`, config | `allkeys-lru/lfu`, set TTLs |
| Latency spikes every N minutes on Redis | RDB fork, big key delete, active expiry burst | `INFO persistence` latest_fork_usec, slowlog | disable persistence for cache, `UNLINK`, jitter |

Observability checklist: hit ratio (global and per key-prefix), miss latency vs hit latency separately,
evictions/s, expirations/s, memory used vs `maxmemory`, connected clients, ops/s per shard (skew), loader
concurrency and queue depth, singleflight coalesced count, stale-served count, cache error/timeout rate,
and the *invalidation lag* if event-driven.

## 15. Labs and project map

Labs are in `labs.md` (language-agnostic, driven by `sdm` and Docker Compose from `infra/`); the project is in
`project.md`. They map to this lesson as follows (the order below is the order in `labs.md`):

1. Generate key traces with Zipf and uniform skew (`sdm gen keys`), measure skew, compare with the table in section 3.
2. Policy comparison and hit-ratio curves with `sdm sim cache` (LRU, LFU, FIFO, CLOCK, 2Q, ARC) with sweeps (sections 3, 9, 10).
3. Redis cache-aside in front of Postgres, measured with `sdm load http` (sections 4, 6).
4. Stampede reproduction and fixes: coalescing, locks, early expiry, serve-stale (section 8.1).
5. Race-condition reproduction (stale cache) and fix: delete-after-write, versions (section 8.5).
6. Hot-key experiment on Redis Cluster (`infra/compose/redis-cluster.yml`) (section 8.3).
7. Avalanche experiment: synchronized vs jittered TTL (section 8.4).
8. Memory sizing: measure bytes per entry, fragmentation, compare to the model (section 10).

## 16. Day-by-day plan (1.5-3 h per day; 8 days)

| Day | Focus | Do |
|---|---|---|
| 1 | Theory: locality, Zipf, hit-ratio math | Read sections 1-5. Work the hit-ratio and p99-mixture formulas by hand for three scenarios. Lab 1 (traces). Start `drills.md` estimation drills 1-3. |
| 2 | Eviction policies and sizing | Read sections 9-10. Lab 2 (`sdm sim cache` sweeps). Re-implement the LRU from 13.1 in your language of choice, differential-test against `sdm sim cache --policy lru`. Optional: add the TinyLFU admission from 13.3 to your LRU and compare. |
| 3 | Patterns and the real cache path | Read sections 6-7. Lab 3 (Redis in front of Postgres, measured with `sdm load`). Record latency histograms for hit/miss paths. |
| 4 | Stampede, penetration | Read 8.1-8.2. Lab 4. Implement singleflight and XFetch (see 13.2, 13.4). Compare backend request counts before and after. |
| 5 | Consistency races | Read 8.5. Lab 5. Write the interleavings as a timeline in your design notes; add a versioned fill and prove with a stress test that it removes stale entries. |
| 6 | Hot keys, avalanche | Read 8.3-8.4, 11. Labs 6 and 7. `drills.md` failure drills ("Redis down", "one shard down"). |
| 7 | Redis internals, multi-tier, warmup | Read sections 11-12. Lab 8 (memory sizing). Draw the L1/L2 invalidation design for a service of your choice. |
| 8 | Project kickoff | Read `project.md`. Fill in Requirements, Estimation, API, Data model in the design doc (`templates/design-doc.md`). Begin building; the project spans additional sessions. Finish with `review.md`. |

## 17. Anti-patterns and interview traps

* **"Add Redis" as a first reaction.** Check the query plan, the index, the buffer pool hit rate, and the
  N+1 patterns first. A cache hides inefficiency and adds failure modes; fix the root cause when it is cheap.
* **Caching without TTL** ("we invalidate on write"). The first lost invalidation lives forever.
* **Update-the-cache-on-write** without versions (race C), and **delete-before-write** (race A).
* **Treating the cache as a durable store.** Redis with `appendfsync everysec` and async replication is not
  your system of record. Keeping sessions or carts there is a business decision, not a default.
* **No stampede protection on a hot, expensive key.** The classic outage.
* **Identical TTLs for bulk-loaded data.**
* **Caching errors.** A 500 or timeout cached as an empty result. Cache only successes and definitive
  not-founds.
* **Unbounded key cardinality.** Putting timestamps, session IDs, or unsorted query parameters in keys
  ensures hits near zero and memory full of garbage. Normalize keys (sort query params, lowercase).
* **Caching per-user data in a shared cache keyed without user identity**, the privacy incident (CDN or
  `Vary` misconfiguration).
* **Big objects and chatty access.** 100 sequential `GET`s instead of one `MGET` or pipeline; 5 MB blobs.
* **Retry storms against a failing cache or DB** with no backoff, jitter, or budget (a later module).
* **Measuring only average hit ratio.** Use per-prefix hit ratio, miss latency, and fan-out all-hit rate.
* **Claiming "consistent" caching.** Be precise: say eventually consistent with bounded staleness T, and
  say what happens at the edges.

Interview traps. (1) "How do you keep cache and DB consistent?" The weak answer is "delete the cache on
write." The strong answer enumerates the interleavings (B, D, E), names versions/leases/CDC, and states the
staleness bound. (2) "The cache went down, what happens?" Strong: quantify the miss stream, name the
protection ladder, discuss metastability. (3) "Which eviction policy?" Strong: "depends on scan behaviour and
skew; I'd replay a trace; for L1 W-TinyLFU, for Redis `allkeys-lfu` if the popularity is stable, otherwise
`allkeys-lru`." (4) "Write-through vs write-behind?" Strong: durability and loss window of write-behind,
ordering, and why the DB is not the source of truth during the window. (5) "How big should the cache be?"
Strong: hit-ratio curve, working set, bytes including overhead, and the backend capacity at the cold-ish hit ratio.

## 18. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapters on replication, derived
  data, and the stream/CDC discussion that underpins cache invalidation.
* Rick Nishtala et al., "Scaling Memcache at Facebook", NSDI 2013 (leases, mcrouter, regional pools, gutter).
* Andrea Vattani, Flavio Chierichetti, Keegan Lowenstein, "Optimal Probabilistic Cache Stampede Prevention",
  PVLDB 2015.
* Gil Einziger, Roy Friedman, Ben Manes, "TinyLFU: A Highly Efficient Cache Admission Policy", ACM Transactions
  on Storage, 2017.
* Nimrod Megiddo, Dharmendra Modha, "ARC: A Self-Tuning, Low Overhead Replacement Cache", FAST 2003.
* Theodore Johnson, Dennis Shasha, "2Q: A Low Overhead High Performance Buffer Management Replacement
  Algorithm", VLDB 1994.
* Laszlo Belady, "A study of replacement algorithms for a virtual-storage computer", IBM Systems Journal, 1966.
* Graham Cormode, S. Muthukrishnan, "An Improved Data Stream Summary: The Count-Min Sketch and its
  Applications", Journal of Algorithms, 2005.
* Lee Breslau et al., "Web Caching and Zipf-like Distributions: Evidence and Implications", INFOCOM 1999.
* Berk Atikoglu et al., "Workload Analysis of a Large-Scale Key-Value Store", SIGMETRICS 2012.
* Nathan Bronson et al., "Metastable Failures in Distributed Systems", HotOS 2021.
* Betsy Beyer et al. (eds.), *Site Reliability Engineering* (Google, O'Reilly, 2016): "Addressing Cascading Failures".
* RFC 9111 (HTTP Caching) and RFC 5861 (HTTP Cache-Control Extensions for Stale Content).
* Redis documentation: "Redis as an LRU cache", "Redis persistence", "Redis cluster specification", "Client-side caching in Redis".
* Salvatore Sanfilippo (antirez), the Redis `redis.conf` comments on `maxmemory-policy` and LFU tuning.
* Alex Petrov, *Database Internals* (O'Reilly, 2019): buffer management and page cache chapters.
