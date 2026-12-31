# Module 15a: Case studies I, core product designs

Seven designs worked end to end: URL shortener, rate limiter service, Dynamo-style key-value store, news feed, chat with presence and receipts, notification system, and unique ID generator. Each follows the same template, so you can see which decisions are structural (they recur) and which are specific to the product.

Prerequisites: modules 00 (method and estimation), 03-05 (data modeling, databases, scaling and consistency), 06 (caching), 07 (load balancing), 08 (messaging), 09 (distributed systems theory), 10 (reliability). This module applies them; it does not re-teach them. Where a mechanism is covered earlier, it is named and used, not rederived.

Conventions: every number marked `~` is approximate or hardware-dependent. Peak traffic is assumed to be 3x the daily average unless stated. A day is 86,400 s, so 1M requests/day is 11.6 requests/s. Exercises are language-agnostic (HTTP, SQL, files, metrics); Rust appears only in the examples in section 10.

---

## 1. Why case studies, and how to read them

Interviews and design reviews fail in predictable ways: the candidate draws boxes before fixing requirements, skips estimation so cannot say whether one Postgres is enough, names Kafka without saying what ordering or durability it buys, and never discusses what breaks. The case studies below are written the way a staff engineer writes a design doc: numbers first, the data model next, failure analysis as a first-class section, and rejected alternatives with the reason for rejection.

Three habits to build while reading:

1. **Derive the architecture from the numbers.** If peak writes are 3.5k/s and storage is 55 TB over 5 years, "shard by hash of code" follows. If you cannot point to the number that forced a box, delete the box.
2. **Find the single hard problem.** Each design has one: collision-free code allocation under 100:1 reads (shortener), atomic check-and-decrement at 500k/s (limiter), conflict resolution without coordination (KV), write amplification from celebrities (feed), per-conversation ordering with stateful connections (chat), head-of-line blocking between priorities (notifications), clocks (IDs). Spend most of your time there.
3. **Ask "what if the requirement changes?"** A design that cannot absorb a plausible change is overfit. Each section ends with three variations and their consequences.

### The template (used in every section)

| Part | Question it answers |
|---|---|
| Requirements | Functional list, non-functional targets (availability, latency percentile, durability, consistency), explicit non-goals |
| Estimation | QPS avg and peak, storage per record and total, bandwidth, memory for caches, node counts. Show the arithmetic |
| API | Endpoints, idempotency, error semantics, pagination |
| Data model | Entities, keys, access patterns, ERD |
| Architecture | Components, data flow, sync vs async boundaries |
| Deep dives | The two or three mechanisms that decide whether it works |
| Failure analysis | Per component: symptom, blast radius, detection, mitigation |
| Capacity plan | Nodes, headroom, when the next bottleneck appears |
| Trade-offs and rejected alternatives | What else was possible and why not |
| Evolution | What changes at 10x, and what you build later, not now |

### Scoring yourself (rubric used by review.md)

Each design is scored out of 100 with the same weights; the per-design line under "Rubric" lists what full marks require.

| Dimension | Points |
|---|---|
| Requirements and non-goals (measurable, includes SLOs) | 10 |
| Estimation (arithmetic shown, assumptions stated, sanity-checked against a single-node ceiling) | 15 |
| API and data model (idempotency, keys chosen from access patterns, ERD correct) | 15 |
| Architecture (every component justified by a number or requirement) | 15 |
| Deep dives (actual mechanism, formulas, counter-example) | 20 |
| Failure analysis (at least 5 concrete failures with detection and mitigation) | 15 |
| Trade-offs, rejected alternatives, evolution | 10 |

70 is competent, 85 is staff-level. Deduct automatically for any unquantified claim ("scales well") and for any component without a failure story.

---

## 2. Design 1: URL shortener at 100M new URLs/day with analytics

### 2.1 Requirements

Functional: create a short code for a long URL (optional custom alias, optional expiry); redirect `GET /{code}` to the long URL; per-code analytics (clicks over time, unique visitors, country, referrer); delete or block a code.

Non-functional: redirect p99 under 50 ms server-side (from the edge region), 99.99% redirect availability, creation 99.9%; durability: an acknowledged mapping is never lost; analytics may lag up to 60 s and may be approximate (1-2% error on counts is acceptable, unique counts approximate). Codes are not guessable in sequence order (privacy, anti-scraping).
Non-goals: link preview, QR rendering, user-facing editing of the target.

### 2.2 Estimation

- Writes: 100M/day = 1,157/s avg; peak 3x = ~3.5k/s.
- Reads (assume 100:1): 10B redirects/day = 115.7k/s avg; peak ~350k/s.
- Record: code 7 B + long URL ~100 B avg + owner 8 B + timestamps 16 B + row overhead and primary-key index ~ 170 B, call it 300 B with a secondary index. 100M x 300 B = 30 GB/day, 11 TB/year, ~55 TB over 5 years, before replication (x3 = 165 TB).
- Code space: 5 years = 182.5B URLs; 62^7 = 3.52 x 10^12, so 5.2% occupancy. With random codes, the probability that one new code collides is the occupancy: up to 5.2% per insert at the end. That is not negligible; collision handling is a hot path, not an edge case. (Length 6 gives 5.7 x 10^10 codes and would be full in under 2 years.)
- Cache: traffic is Zipf-like. Caching the top 100M codes (~150 B each, ~15 GB plus overhead, ~25 GB) typically yields a 95%+ hit ratio (approximate, depends on skew; measure with `sdm sim cache`). Misses: 350k x 5% = 17.5k reads/s at peak on the database.
- Analytics: 115.7k events/s avg, 350k peak. At ~100 B/event raw that is ~1 TB/day raw, ~10 GB/day after minute-level rollups (approximate).
- Bandwidth: a redirect response is ~300-500 B on the wire; 350k/s x 0.5 KB = ~175 MB/s = 1.4 Gbit/s at the edge.

### 2.3 API

```
POST /v1/urls          {long_url, alias?, expires_at?}  -> 201 {code, short_url} | 409 alias taken | 422 invalid/blocked URL
                       Idempotency-Key header: retry returns the same code
GET  /{code}           -> 302 Location: long_url | 404 | 410 (expired/blocked)
GET  /v1/urls/{code}/stats?from=&to=&granularity=hour -> {clicks:[...], uniques:[...], by_country:{...}}
DELETE /v1/urls/{code} -> 204
```

Redirect status code: 301 is cacheable by browsers and intermediaries indefinitely, so repeat clicks never reach you and analytics undercount, and you cannot revoke a link for clients that cached it. 302 (or 307) is not cached by default and keeps you in the loop. Use 302 with an explicit short `Cache-Control: max-age` only if you accept the undercount.

### 2.4 Data model

```mermaid
erDiagram
    USER ||--o{ URL_MAPPING : owns
    URL_MAPPING ||--o{ CLICK_EVENT : receives
    URL_MAPPING ||--o{ CLICK_ROLLUP_MINUTE : aggregates
    USER {
        bigint user_id PK
        text email
        timestamptz created_at
    }
    URL_MAPPING {
        char7 code PK
        text long_url
        bigint owner_id FK
        timestamptz created_at
        timestamptz expires_at
        boolean is_blocked
    }
    CLICK_EVENT {
        char7 code FK
        timestamptz ts
        text country
        text referrer_host
        text ua_class
        bigint visitor_hash
    }
    CLICK_ROLLUP_MINUTE {
        char7 code PK
        timestamptz minute_ts PK
        bigint clicks
        blob visitors_hll
    }
```

Access patterns drive the keys: lookup by `code` only (point read) so the store can be a hash-partitioned KV table; there is no range scan. `owner_id` listing needs a secondary index, which is small (users x their links) and can live in a separate non-hot table. Click events go to a columnar store (ClickHouse in `infra/compose/clickhouse.yml`), never to the mapping database.

### 2.5 Architecture

```mermaid
flowchart LR
    C[Client] --> E[Edge / LB]
    E --> R[Redirect service, stateless]
    R -->|hit| K[(Redis cache)]
    R -->|miss| D[(Mapping store, hash-sharded)]
    R -.async, buffered.-> Q[[Kafka: clicks]]
    Q --> A[Stream aggregator]
    A --> CH[(ClickHouse rollups)]
    E --> W[Create service]
    W --> G[Code allocator]
    W --> D
    W --> B[URL safety check]
    S[Stats API] --> CH
```

The redirect path has exactly two dependencies on the critical path (cache, then mapping store) and one off it (click queue). If Kafka is down, the redirect service drops or spools events locally; redirects must never fail because analytics did.

### 2.6 Deep dives

**Code allocation.** Four options.

| Approach | Mechanism | Strengths | Weaknesses | Choose when |
|---|---|---|---|---|
| Hash + truncate + retry | base62(hash(url, salt)) % 62^7; conditional insert; bump salt on conflict | Stateless, same URL maps deterministically on attempt 0 | Collision rate = occupancy (up to ~5%); needs conditional write; hash is predictable unless salted with a secret | Low-to-moderate occupancy, dedup wanted |
| Counter + base62 | Allocate integer, encode | Zero collisions, no retries | Sequential codes are enumerable; needs allocator. Fix: apply a keyed bijection (Feistel or multiply by a constant coprime to 62^7 mod 62^7) before encoding | Default for high volume |
| Pre-generated key pool | Offline job fills a table of unused random codes; servers lease batches of 1,000 | Random-looking, O(1) allocation | Pool service to operate; leased-but-unused codes are lost on crash (harmless: space is huge) | You need random-looking codes and zero retries |
| Random + conditional insert | Draw 42 random bits, insert if absent | Simple | Same retry rate as hash; no determinism | Prototypes |

Block leasing for the counter approach: each create-service instance leases a range of 10,000 IDs from a strongly consistent counter (a single Postgres sequence or an etcd key); at 3.5k writes/s peak across, say, 20 instances each instance touches the coordinator about once per minute. A crash wastes at most one block. The 62^7 space has ~5% occupancy at 5 years, so wasted blocks are irrelevant.

Dedup ("same long URL gives the same code") is a product decision with a cost: it needs a unique index on a hash of the long URL (extra ~16 B per row plus a second write path) and breaks per-user analytics (two users sharing one code share stats). Default: no global dedup; optional per-owner dedup.

**Caching and the stampede.** Cache-aside with TTL jitter. A viral code expires or is evicted and 50k/s requests miss simultaneously: use request coalescing (single-flight per code per process) plus a short negative cache for 404s (so a scanner iterating random codes does not hammer the database: 404 results cached 30-60 s). Hot-key skew: one code at 100k/s lands on one Redis shard; mitigate with a per-process in-memory L1 (TTL 1-5 s). Blocking a code needs invalidation: L1 TTL bounds how long a blocked link can still redirect (state this as the SLO: "blocked within 5 s").

**Analytics pipeline.** Redirect service puts an event on a bounded in-memory queue; a background thread batches (e.g., 1,000 events or 200 ms) into Kafka keyed by `code`. Keying by code gives per-code ordering and lets the aggregator hold per-code state without shuffles, but a viral code then maps to one partition: for the top-N hot codes add a random suffix to the key and merge at query time. The aggregator emits minute rollups; ClickHouse `SummingMergeTree`-style tables absorb at-least-once duplicates only if you deduplicate by event id upstream, otherwise clicks are over-counted after a consumer restart; accept the ~0.1% inflation or dedupe within the aggregator window. Uniques use HyperLogLog (Redis HLL is 12 KB max per key at 0.81% standard error); merge HLLs per minute into hour and day.

### 2.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Redis down | Hit ratio 0, DB reads jump 20x to ~350k/s peak | Cache hit ratio alert, DB CPU | L1 absorbs the hottest; admission control (shed to 503 with Retry-After when DB queue exceeds a bound); cache warm-up before re-adding |
| One DB shard down | ~1/16 of cache misses fail | Per-shard error rate | Replicas promoted; cached codes keep working; creates for that shard re-routed by re-leasing blocks to healthy shards (code space is shard-independent if shard = hash(code)? No: shard follows the code, so allocate codes by shard, then lease per shard) |
| Kafka outage | Stats stale | Consumer lag, producer queue depth | Drop-oldest bounded buffer; replay from edge logs |
| Allocator down | Creates fail | Lease error rate | Instances hold 10,000-ID blocks; ~3 s of headroom at 3.5k/s per instance...tune block size to cover the allocator's RTO |
| Hash collision storm (bad salt) | Retry rate above 10% | Retries per create metric | Cap retries at 5; switch to counter allocation |
| Malicious URL abuse | Phishing complaints | Safe-browsing check hits, abuse reports | Check at create and at redirect for new links under 24 h old; block flag + L1 invalidation |

### 2.8 Capacity plan

Mapping store: 55 TB x3 replicas over 5 years; 16 shards at ~3.5 TB logical each (x3 = 10 TB per shard group over 5 years), start with 4 shards and split by hash range (see module 05) as volume grows; keep each shard under ~2 TB per primary for restore time. Redis: 3-6 shards of ~16 GB at 100k ops/s each leaves 2x headroom. Redirect service: if one 8-core instance does ~25k redirects/s (approximate; measure), 350k peak needs 14, deploy 24 across 3 zones so losing a zone leaves 16. Re-evaluate when cache hit ratio drops below 93% (working set grew) or any DB shard exceeds 60% CPU.

### 2.9 Trade-offs and alternatives rejected

- SQL vs wide-column/KV for mappings: access is purely by key, volume is 55 TB; a KV model is natural, but Postgres sharded by `hash(code)` is acceptable and gives conditional insert and familiar operations. Rejected: one big unsharded Postgres (55 TB, 17.5k reads/s fine, but restore/vacuum time and single-writer ceiling at ~10-30k simple inserts/s, approximate).
- Synchronous analytics write: rejected, couples redirect latency and availability to the analytics store.
- Global dedup: rejected, see above.
- Consistent-hash cache with client-side routing vs Redis Cluster: either works; Cluster chosen to avoid building routing.

### 2.10 Evolution

At 10x (1B creates/day, 100B redirects/day): move redirects to the edge (CDN worker with a replicated KV and a regional cache), keep the origin for misses; add a Bloom filter (~9.6 bits/key for 1% false positives) of existing codes in front of the DB to short-circuit scanner traffic; shift to 8-character codes.

### 2.11 Variations

1. **Custom aliases are the main product.** Aliases are user-chosen so you cannot pre-allocate; uniqueness becomes a strongly consistent check per alias, shard by `hash(alias)` and allocate generated codes in the same keyspace (reserve a regex-disjoint range, e.g. generated codes are always exactly 7 base62 chars, aliases must contain `-` or differ in length). Squatting and offensive-alias moderation become features.
2. **Links must be revocable within 1 s globally.** L1 TTLs and CDN caching are no longer acceptable. Revocation becomes a push: publish "block code" on a pub/sub channel that every redirect instance subscribes to, plus a periodic full-set reconciliation; edge caches must honor purge APIs. Cost: lower cache TTLs, more origin traffic.
3. **Analytics must be exact and real-time (billing per click).** Approximate HLL and at-least-once are out. Use an idempotent event id (UUIDv7 from the redirect node), a transactional outbox to Kafka, exactly-once-effect aggregation (dedupe on event id in a keyed state store), and accept 5-10x the cost and a few seconds of extra latency. Bot filtering becomes part of the definition of a click.

### 2.12 Lab spec (lab 15a.1)

Generate the corpus and trace: `sdm gen urls --count 5m --dup-rate 0.1 --seed 101 --format csv --out urls.csv`; `sdm gen trace --kind shortener --rate-per-sec 2000 --duration 120s --seed 102 --out trace.csv`. Bulk-load into the Postgres stack (`infra/compose/postgres.yml`) with a unique index on `code`, front with Redis (`redis.yml`). Replay with `sdm load http --url http://localhost:PORT --trace trace.csv --rps 2000 --duration 120s --warmup 10s --report json`. Measure hit ratio, DB reads/s, p50/p99/p999. Expected: p99 under 20 ms with hit ratio above 90%; with Redis stopped (break-it step), DB reads/s rises by roughly the inverse of the miss ratio. Also run the collision experiment: allocate 5M codes of length 4 with hash-and-retry and compare retries to n^2/2S (see the Rust example).

### 2.13 Build spec (scaled down)

Implement `POST /v1/urls`, `GET /{code}`, `GET /v1/urls/{code}/stats` as above, any language, any store. Acceptance: (a) 5M pre-loaded codes, 0 duplicate codes (`SELECT code, count(*) ... HAVING count(*) > 1` returns nothing); (b) sustain 2,000 redirects/s for 5 min at p99 < 20 ms with Zipf trace, hit ratio > 90%; (c) kill the cache: availability stays above 99% at 500 redirects/s with p99 < 100 ms; (d) after the load, per-code click counts in stats equal the trace's ground truth within 1% and are visible within 60 s; (e) 200 concurrent creates with the same alias yield exactly one 201 and 199 409s.

**Rubric focus:** full marks need the occupancy-equals-collision-probability argument, 301 vs 302 reasoning, hot-key handling, and analytics failure isolated from redirects.

---

## 3. Design 2: Rate limiter as a service

### 3.1 Requirements

A shared service called by API gateways and internal services: `check(key, rule, cost)` returns allow or deny with remaining and retry-after. Rules per tenant/endpoint/user/IP; burst-tolerant; configurable at runtime. Targets: 500k checks/s peak, added p99 < 2 ms (same region), accuracy within 5% of configured limit under normal operation, availability 99.99% *as a dependency*, which means the caller's behavior when the limiter is down is part of the design (fail-open by default, fail-closed for abuse-sensitive rules like login attempts). Non-goals: billing-grade metering, global exactness across regions.

### 3.2 Estimation

- 500k checks/s peak. Active keys ~10M (users x endpoints active in the window). State per key: tokens (8 B) + timestamp (8 B) + key (~40 B) + Redis overhead (~100 B) = ~150 B x 10M = ~1.5 GB. Memory is trivial; **operations per second are the constraint**.
- A single Redis shard handles ~100k simple ops/s (approximate; a Lua script doing read-modify-write is perhaps 50-80k/s; measure). 500k/s needs 8-10 shards at 50-60% utilization. Network: each check is one round trip ~0.3-0.5 ms in-AZ (approximate), within the 2 ms budget but no room for two round trips or cross-region calls.
- Reduce load with local pre-aggregation (section 3.6): cuts central ops by 5-20x for heavy keys.

### 3.3 API

```
POST /v1/check   {rule: "api.read", key: "tenant:42", cost: 1} -> 200 {allowed: true, remaining: 87, retry_after_ms: 0, limit: 100}
                 (deny still returns 200 with allowed=false; transport errors are the only non-2xx)
PUT  /v1/rules/{rule}  {algorithm: "token_bucket", rate: 100, per: "1s", burst: 200, fail: "open"}
GET  /v1/rules
```

Callers translate a deny into HTTP 429 with `Retry-After` (seconds); many APIs also send `X-RateLimit-Limit/Remaining/Reset` headers (a de facto convention; an IETF draft exists for `RateLimit` headers, so treat the exact names as not standardized).

### 3.4 Data model

```mermaid
erDiagram
    TENANT ||--o{ RULE : configures
    RULE ||--o{ BUCKET_STATE : "instantiated per key"
    TENANT {
        bigint tenant_id PK
        text name
    }
    RULE {
        text rule_id PK
        bigint tenant_id FK
        text key_template
        text algorithm
        bigint rate_per_sec
        bigint burst
        text fail_mode
        int version
    }
    BUCKET_STATE {
        text key PK
        bigint micro_tokens
        bigint last_refill_us
    }
```

Rules live in a relational store, pushed to limiter nodes by watch or polling (version number). `BUCKET_STATE` lives only in Redis, with TTL equal to the time to refill from empty (`burst / rate` seconds): after that time the bucket is full, which is also its default state, so expiry loses nothing.

### 3.5 Architecture

```mermaid
flowchart LR
    GW[API gateway] -->|check| L[Limiter node: rule cache + local lease]
    L -->|Lua EVAL, hashed by key| R1[(Redis shard 1)]
    L --> R2[(Redis shard N)]
    CFG[(Rules DB)] -->|watch| L
    L -.metrics.-> P[Prometheus]
    GW -->|on error| F{fail mode}
    F -->|open| ALLOW[allow]
    F -->|closed| DENY[429]
```

### 3.6 Deep dives

**Algorithm comparison.**

| Algorithm | State | Behavior | Weakness | Use |
|---|---|---|---|---|
| Fixed window counter | 1 int + window id | Simple | Up to 2x limit across a window boundary (limit in last second of window N plus limit in first second of N+1) | Coarse quotas (daily) |
| Sliding window log | timestamp per request | Exact | O(limit) memory per key | Small limits needing exactness (e.g., 5 logins/min) |
| Sliding window counter | 2 ints | Estimate = prev x (1 - elapsed/window) + curr | Assumes even distribution inside previous window; approximate | General purpose, cheap |
| Token bucket | tokens + timestamp | Allows burst up to B, long-run rate R | Burst may surprise downstream | API limits; default |
| Leaky bucket (as queue) | queue depth | Smooths output to constant rate | Adds latency; queue memory | Protecting a fixed-rate downstream |
| GCRA | 1 timestamp (theoretical arrival time) | Equivalent to token bucket, one value | Less intuitive | Memory-minimal, Redis-friendly |

**Atomic check-and-decrement.** Read-modify-write over two round trips races (two gateways read 1 token, both decrement). Options: a Lua script (Redis executes it atomically, single-threaded), or optimistic `WATCH/MULTI`. Lua pseudocode: `tokens = min(burst, tokens + (now - last) * rate); if tokens >= cost then tokens -= cost; allowed; end; set tokens, last; PEXPIRE ceil(burst/rate*1000)`. Use the server's clock inside the script (Redis `TIME`; script effects replicate in Redis 7) rather than client clocks: client skew of 50 ms on a 100 req/s limit creates 5 phantom tokens per refill. The Rust core in section 10 shows the integer arithmetic with `now` injected.

**Distributed accuracy: local leases.** To avoid one central op per request, each limiter node requests a lease of k tokens (say 5% of burst) from the shard and serves locally until empty or the lease TTL (e.g., 100 ms) expires. Maximum over-admission is bounded by `nodes x k` tokens in the worst case (every node holds an unspent lease when the bucket is also drained). For a limit of 100/s with 20 nodes you cannot use leases (k would be 5, error 100%); for 10,000/s tenants you can. So: **leases for heavy keys, direct checks for light keys**, chosen per rule.

**Hot key.** One tenant at 200k/s is one key on one shard. Options: split into S sub-buckets (`tenant:42#0..S-1`) each with rate/S, route requests randomly; accuracy degrades by up to the imbalance of random routing (~1/sqrt(requests per sub-bucket per refill interval)), or use leases. Accept that a limit is a statistical, not exact, bound at that scale.

**Failure policy.** Fail-open on timeout (e.g., 5 ms client timeout) protects availability but means an outage of the limiter is an outage of limiting; fail-closed protects against abuse but converts a limiter bug into a total outage. Best practice: per-rule choice, plus a local in-process fallback limiter (rate/nodes) used when the central one is unreachable, which degrades to approximate rather than none.

**Retry amplification.** Deny at the edge, but clients retry: a 429 with no jitter hint causes synchronized retries. Return `Retry-After` with jitter (+/- 20%), and count retries against the same bucket (retries cost tokens).

### 3.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Redis shard down | Checks for 1/N of keys time out | Timeout rate per shard | Fail mode per rule; replica promotion; local fallback |
| Latency spike on shard (big key scan, fork for RDB) | Added p99 > 2 ms | Limiter latency histogram | Timeouts at 5 ms; avoid `KEYS`; schedule persistence off-peak or run without persistence (state is reconstructible) |
| Rule push lags | Old limits enforced | Rule version skew gauge | Versioned rules, alert on skew > 30 s, rollback |
| Clock jump on limiter nodes | Mass refill or freeze | Token anomaly metrics | Use Redis `TIME`; clamp negative elapsed to 0 |
| Hot tenant saturates shard | Collateral latency for other tenants on shard | Per-key op counters (sample) | Sub-buckets, leases, move key to dedicated shard |
| Failover loses recent state | Brief over-admission | n/a | Accept: bounded by burst per key |

### 3.8 Capacity plan

10 Redis shards (each with one replica) for 500k/s peak at ~50% utilization; 24 limiter nodes (stateless; ~25k checks/s each, approximate). Rules cache is a few MB. Grow shards when per-shard ops/s exceeds 60% of the measured ceiling.

### 3.9 Trade-offs and rejected alternatives

Central strongly consistent counter (Postgres, etcd): rejected, 500k/s of writes. Gossip-based eventual counters across nodes: attractive (no central dependency) but convergence time makes bursts over-admit by roughly `nodes x rate x gossip_interval`; acceptable for soft limits. In-gateway limiting only (no service): zero added latency but each of N gateways enforces rate/N and a skewed load balancer makes limits wrong; fine for single-gateway products.

### 3.10 Evolution

Multi-region: give each region a budget (e.g., 50/30/20 of the global limit) and rebalance every few seconds based on observed usage; global exactness is not attainable without cross-region round trips (tens to 100+ ms). Add cost-based limits (tokens proportional to query cost) and concurrency limits (in-flight caps) alongside rate limits.

### 3.11 Variations

1. **Limits per customer must be exact (contractual quotas, monthly).** Use a durable counter (Postgres or a replicated KV with transactions) with batched decrement leases: reserve 1,000 units at a time from the durable counter; unused units on crash are returned on a reconciliation sweep. Latency stays low, exactness is bounded by outstanding leases and is auditable.
2. **Limiter must sit on a 1M-RPS edge with 0.3 ms budget.** Central calls are impossible per request. Pure local token buckets with periodic rate re-assignment (each node gets rate/N, rebalanced from observed per-node demand every 1 s). Accept ~10-20% inaccuracy under skew.
3. **Limits must apply across a cascade (user, tenant, global) atomically.** One Lua script per tenant shard cannot cover keys on different shards. Hash all three keys to one shard via hash tags (`{tenant42}:user7`), which is only possible when the cascade is hierarchical under one tenant; the global level uses leases.

### 3.12 Lab spec (lab 15a.2)

Run `sdm backend --port 9001` as the protected upstream and your limiter in front of it with a rule of 200 req/s, burst 400. Drive: `sdm load http --url http://localhost:LIMITER/ --rps-profile "0s:100,20s:100,40s:600,80s:600,100s:100" --duration 110s --report json`. Check `status_counts`: allowed 2xx rate must settle at ~200/s while offered load is 600/s (achieved_rps minus 429s), the first ~400 requests above the limit pass as burst, and recovery to 100% allowed within burst/rate = 2 s after load drops. Break it: run two limiter instances sharing one rule with local-only buckets and show over-admission ~2x; then share state in Redis and show it disappears. Also stop Redis and compare fail-open vs fail-closed via `status_counts`.

### 3.13 Build spec

`POST /v1/check` as above. Acceptance: with a 1,000/s rule and 5,000/s offered for 60 s through 2 limiter instances sharing Redis, allowed rate is 1,000/s +/- 5% after the burst; check p99 < 3 ms at 5,000 checks/s on a laptop; concurrent correctness test: 10,000 simultaneous requests against a bucket with burst 1,000 and rate ~0 admit exactly 1,000; Redis stopped: limiter answers within the 5 ms timeout and obeys the rule's fail mode; clock-jump test (server time goes back 10 s) does not mint tokens.

**Rubric focus:** atomicity argument with the race counter-example, boundary-burst of fixed window, lease error bound, explicit fail mode.

---

## 4. Design 3: Key-value store (Dynamo-style)

### 4.1 Requirements

`put(key, value)`, `get(key)`, `delete(key)`; values up to 1 MB (typical 1 KB); always-writable under node and network failures (AP in CAP terms); tunable consistency per request; horizontal scale by adding nodes; single-digit-ms p99 reads at 200k ops/s; durability: an acknowledged write survives loss of any one node. Non-goals: transactions across keys, secondary indexes, range scans across partitions.

### 4.2 Estimation

- 10B keys x 1 KB = 10 TB logical; replication factor N=3 = 30 TB. LSM space amplification and headroom: plan to run at 60% disk, so 50 TB provisioned; with 4 TB NVMe per node that is ~13 nodes, use 16.
- 200k ops/s, 90% reads. With R=W=2: a read touches 2 replicas (some systems read data from one and a digest from the other), a write touches 3 (acknowledged after 2). Replica operations: 180k x 2 + 20k x 3 = 420k/s, ~26k/s per node at 16 nodes, comfortable for NVMe-backed LSM (approximate; measure).
- Ring balance with V virtual nodes per node: load standard deviation scales roughly as 1/sqrt(V); V=128 gives ~9% (approximate); `sdm sim shard` measures it. Adding the (N+1)th node moves ~1/(N+1) of keys: 1/17 = 5.9% going from 16 to 17 nodes.

### 4.3 API

```
PUT    /kv/{key}   headers: X-Consistency: one|quorum|all ; X-Context: <opaque version context>   body: value  -> 200 {context}
GET    /kv/{key}   headers: X-Consistency                -> 200 {values:[{value, context}...]}   (multiple values = siblings)
DELETE /kv/{key}   -> 200 (writes a tombstone)
```

Returning siblings to the client is the honest API of a store that does not discard concurrent writes; "last write wins" hides the loss. Provide both modes.

### 4.4 Data model

```mermaid
erDiagram
    NODE ||--o{ VNODE : "owns tokens"
    VNODE }o--o{ PARTITION_RANGE : "covers"
    PARTITION_RANGE ||--|{ REPLICA : "stored as N"
    REPLICA ||--o{ KV_ENTRY : holds
    NODE {
        string node_id PK
        string address
        string state
    }
    VNODE {
        string node_id FK
        bigint token PK
    }
    PARTITION_RANGE {
        bigint start_token PK
        bigint end_token
    }
    REPLICA {
        bigint start_token FK
        string node_id FK
    }
    KV_ENTRY {
        bytes key PK
        bytes value
        bytes version_vector
        bigint write_ts
        boolean tombstone
    }
```

On disk each node is an LSM tree: write-ahead log, memtable, immutable sorted SSTables, per-SSTable Bloom filters, background compaction. Writes are sequential appends (fast); reads may touch several SSTables (Bloom filters avoid most). Leveled compaction trades write amplification (roughly 10x or more, approximate) for read amplification; size-tiered the reverse.

### 4.5 Architecture

```mermaid
flowchart TB
    CL[Client] --> CO[Coordinator: any node]
    CO -->|hash key to ring position| PL[Preference list: N=3 distinct nodes]
    PL --> A[(Replica A)]
    PL --> B[(Replica B)]
    PL --> C[(Replica C)]
    G((Gossip: membership, failure detection)) --- A
    G --- B
    G --- C
    A <-->|Merkle-tree anti-entropy| B
```

Any node can coordinate (clients may be token-aware to skip a hop). The coordinator sends to all N replicas in the preference list, returns after W acks (write) or R responses (read), reconciles versions, and issues read repair to stale replicas.

### 4.6 Deep dives

**Quorums, and what R+W>N does not give.** With N=3, W=2, R=2 every read set overlaps every write set in at least one replica (R+W>N). That guarantees a read sees the latest *acknowledged* write only if (a) replicas are the same ones (no sloppy quorum), and (b) versions are comparable. Counter-examples: (1) A write reaches 1 replica, fails to reach W=2, and returns an error; that value remains on one replica and a later R=2 read may or may not return it, then a different read may return the old one: reads go back in time, so it is not linearizable. (2) Sloppy quorum: when a preference-list node is down, the write goes to the next healthy node on the ring with a hint; the "quorum" may be entirely outside the true replica set, so R+W>N overlap fails until hinted handoff completes. (3) Concurrent writers to the same key with W=2 each succeed on different pairs: both acknowledged, no total order. Linearizability needs consensus or a single leader per key (see module 09); Dynamo-style systems offer eventual consistency with convergence mechanisms.

| Setting (N=3) | Write availability | Read availability | Latency | Consistency |
|---|---|---|---|---|
| W=1, R=1 | survives 2 failures | survives 2 | lowest | weak; stale reads likely |
| W=2, R=2 | survives 1 | survives 1 | medium | overlap, not linearizable |
| W=3, R=1 | survives 0 | survives 2 | slow writes | read-your-writes if no failures |
| W=1, R=3 | survives 2 | survives 0 | slow reads | same overlap property |

**Versioning and conflict resolution.** Vector clocks (a map node-id to counter) detect causality: clock A dominates B if every counter in A is >= B's; otherwise concurrent, and both are siblings. The Dynamo paper describes returning siblings for application merge (the shopping cart merged by union, which famously resurrected deleted items) and truncating clocks beyond a size threshold. Alternatives: last-write-wins by timestamp (simple, silently loses concurrent writes, and a node with a fast clock wins everything; Cassandra uses client or coordinator timestamps), or CRDTs (merge defined by the data type: counters, sets). Counter-example: two clients add items to a cart concurrently; LWW keeps only one cart. A delete tombstone with a lower timestamp than a re-add is lost by LWW.

**Failure handling.** Gossip with a phi-accrual or fixed-timeout failure detector marks nodes suspect; hinted handoff stores writes for a down node for a bounded time (hours) and replays on return. Anti-entropy: replicas compare Merkle trees over key ranges (tree depth chosen so each leaf covers a small range), transferring only differing ranges. Read repair fixes hot keys opportunistically. Tombstones must be retained for longer than the maximum time a replica can stay down plus repair interval (Cassandra's `gc_grace_seconds` defaults to 10 days = 864,000 s): if a replica that missed a delete returns after tombstones were purged, repair copies the deleted value back to the others (zombie data). This is the classic production incident of eventually consistent stores.

**Membership and rebalancing.** Adding a node takes V random tokens; it streams the ranges it now owns from current owners while they keep serving; only ~1/(N+1) of data moves. Streaming throttles (e.g., 50-100 MB/s per node, approximate) set a floor on rebalance time: 30 TB / 17 nodes ≈ 1.8 TB to move at 100 MB/s = ~5 h.

**Hot keys and partitions.** Consistent hashing balances keys, not load: one celebrity key is one preference list. Mitigate by replicating hot keys more widely or caching; there is no free fix.

### 4.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Node crash | Writes at W=2 still succeed, hints accumulate | Gossip down state, hint backlog | Replace node, stream data; repair after |
| Network partition (2|1 of a preference list) | Majority side serves quorum; minority serves only at CL=one | Cross-node error rates | Choose CL per request; heal triggers anti-entropy |
| Clock skew (LWW) | Newer write loses to older | Compare write_ts to server time on ingest | Bound skew with NTP monitoring; reject writes with ts > now + bound; prefer version vectors |
| Compaction backlog | Read latency climbs, space amplification | Pending compactions, SSTables per read | Throttle ingest, add nodes, tune compaction |
| Tombstone-heavy scans | Reads time out | Tombstones scanned per read | TTL design, avoid queue-in-KV patterns |
| Slow disk on one replica | p99 up for 1/3 of keys | Per-replica latency | Speculative retry to another replica after p99 deadline |

### 4.8 Capacity plan

16 nodes, 60% disk target, V=128. Alert at 70% disk: adding a node is a 5-hour operation, so trigger by projected fill time less than 3x rebalance time. Keep repair cycles shorter than `gc_grace`-equivalent.

### 4.9 Trade-offs and rejected alternatives

Consensus per key range (Raft groups, as in Spanner-like or CockroachDB-like systems): linearizable, but unavailable on the minority side of a partition and slower on writes (a majority round trip, plus a leader hop); chosen when correctness beats availability. Master-replica with a coordinator service: simpler membership, a single point of failure. Gossip-only vs coordination service (ZooKeeper/etcd) for membership: gossip has no SPOF but slower convergence (O(log N) rounds).

### 4.10 Evolution

Add multi-datacenter replication (per-DC replica counts, `LOCAL_QUORUM`-style ops), lightweight transactions for the rare key needing compare-and-set (consensus on that key only), secondary indexes as separate maintained tables, tiered storage for cold ranges.

### 4.11 Variations

1. **Requirement: read-your-writes and monotonic reads for users.** Use session stickiness (route a client's reads to the replica it wrote) or return a write timestamp/context the client sends on reads so replicas serve only if caught up; cost: reduced load spreading and handling of failover.
2. **Requirement: compare-and-set (inventory, uniqueness).** Quorums cannot do it. Add a per-key Paxos/Raft round (Cassandra's lightweight transactions are Paxos-based) costing ~4 round trips; restrict to the keys that need it.
3. **Requirement: range scans over ordered keys.** Hash partitioning destroys order. Switch to range partitioning (Bigtable-style tablets) with a metadata service, accepting hot-range risk for monotonically increasing keys (timestamps), mitigated by key salting or bucket prefixes.

### 4.12 Lab spec (lab 15a.3)

Use `sdm sim shard --nodes 16 --scheme consistent --vnodes 128 --keys 10m --dist zipf:1.0` for imbalance (max/mean) and `--add-node` for the moved fraction; compare `--vnodes 1,16,128,512`. Then `sdm sim replication --replicas 3 --w 2 --r 2 --failure-rate 0.01 --duration 1h` for availability and stale-read probability across (W,R) pairs. Build the real thing at small scale (3-5 processes on one machine) and drive it with `sdm gen keys --keyspace 1m --dist zipf:1.1 --read-ratio 0.9 --count 2m --seed 31`. Break it with `sdm proxy` between replicas: partition one node and write the same key from two clients; show siblings or LWW loss, then heal and show convergence.

### 4.13 Build spec

3-5 node cluster, N=3. Acceptance: with W=2,R=2 and 1M keys loaded, kill one node during a 5k ops/s mixed workload: error rate under 1% for 10 s then 0, no acknowledged write lost (verify with `sdm util checksum` over the written set versus a full read); bring the node back, it converges within 60 s (anti-entropy or hints) with all replicas' checksums equal; adding a node moves between 15% and 30% of keys at N=3->4 (expected 25%, ring variance); concurrent writes from two partitioned clients produce siblings (or a documented LWW winner) and never silently corrupt.

**Rubric focus:** the three R+W>N counter-examples, tombstone/`gc_grace` zombie, sibling vs LWW, rebalancing time estimate.

---

## 5. Design 4: News feed / timeline

### 5.1 Requirements

Users follow other users; `POST /posts`; `GET /feed` returns the latest posts from followed accounts in reverse chronological order (ranking is out of scope here, but the design must leave a hook). Targets: feed read p99 < 200 ms; post visible to followers within p99 < 5 s (not instantaneous); feed pagination stable under new posts; 99.95% availability for reads. Accounts have heavy-tailed follower counts (median ~100, top accounts tens of millions).

### 5.2 Estimation

- 300M DAU, 10 feed loads/user/day = 3B reads/day = 34.7k/s avg, ~100k/s peak.
- 50M posts/day = 579/s avg, ~1.7k/s peak.
- Average 200 followers. Fan-out on write: 50M x 200 = 10B timeline inserts/day = 115k/s avg, ~350k/s peak. That is 3.4x the read rate in raw ops, which is why pure push is not obviously better.
- Timeline cache: store 800 post IDs per user (8 B each, 6.4 KB) for 300M active users = 1.9 TB of raw IDs; in Redis lists or sorted sets with overhead ~2-3x, ~5 TB across ~80 nodes of 64 GB (approximate). Restricting to users active in the last 30 days (say 60% of the base) cuts memory and writes by ~40% (approximate).
- A celebrity with 50M followers posting once: 50M inserts. At 100k inserts/s aggregate for that job it takes ~500 s, and floods the fan-out queues, delaying everyone's posts behind it.
- Post storage: 50M/day x ~1 KB (text, metadata, media pointers) = 50 GB/day, 18 TB/year.

### 5.3 API

```
POST /v1/posts            {text, media_ids?}  Idempotency-Key -> 201 {post_id}
GET  /v1/feed?cursor=<post_id>&limit=50  -> {posts:[...], next_cursor}
POST /v1/follow/{user_id}   DELETE /v1/follow/{user_id}
```

Pagination uses a cursor of the last seen post ID (time-ordered ID, design 7), never offset: with offset 50 a new post shifts the window and returns a duplicate.

### 5.4 Data model

```mermaid
erDiagram
    USER ||--o{ POST : authors
    USER ||--o{ FOLLOW : follower
    USER ||--o{ FOLLOW : followee
    USER ||--o{ TIMELINE_ENTRY : "has feed of"
    POST ||--o{ TIMELINE_ENTRY : "referenced by"
    USER {
        bigint user_id PK
        int follower_count
        boolean is_celebrity
        timestamptz last_active_at
    }
    POST {
        bigint post_id PK
        bigint author_id FK
        text body
        timestamptz created_at
        boolean deleted
    }
    FOLLOW {
        bigint follower_id PK
        bigint followee_id PK
        timestamptz created_at
    }
    TIMELINE_ENTRY {
        bigint user_id PK
        bigint post_id PK
    }
```

`FOLLOW` is stored twice: by follower (to compute who a reader pulls from) and by followee (to compute whom a writer pushes to), each sharded on its first column. `TIMELINE_ENTRY` is a bounded per-user list in cache, rebuilt from `POST` by author on a cold miss.

### 5.5 Architecture

```mermaid
flowchart LR
    U[Client] --> API[Feed API]
    API --> TL[(Timeline cache: user -> post ids)]
    API --> PS[(Post store)]
    API --> CE[(Celebrity recent posts cache)]
    P[Post service] --> PS
    P --> K[[Kafka: new-post, key=author]]
    K --> FW[Fan-out workers]
    FW --> GS[(Follower graph by followee)]
    FW --> TL
    API --> GF[(Follower graph by follower)]
```

### 5.6 Deep dives

**Push vs pull vs hybrid.**

| Strategy | Write cost per post | Read cost per feed load | Freshness | Problem |
|---|---|---|---|---|
| Fan-out on write (push) | F inserts (F = follower count) | 1 cache read + hydrate | At write time | Celebrity burst; wasted writes for inactive followers |
| Fan-out on read (pull) | 1 | Merge up to K recent lists, K = number followed (often 200+) | Immediate | Read latency = slowest of K lookups; tail amplification |
| Hybrid | Push for authors below threshold | Cache read + merge C celebrity lists | Mixed | Two code paths; threshold tuning |

The key quantitative point, often missed: for a given celebrity post, push costs F writes and pull costs one lookup per follower feed load that occurs while the post is relevant. If followers load their feed about once per post interval, the op counts are comparable. The reasons to pull celebrities are therefore not op counts but (a) **burstiness**: 50M writes land within seconds and delay everyone else's fan-out, (b) **cacheability**: the celebrity's recent-posts list is one hot key served from memory at 100k+ reads/s, replicated, and (c) **wasted work**: pull pays only for followers who actually read, push also pays for inactive ones. Pick the threshold where per-post fan-out exceeds what a worker pool can absorb within your visibility SLO: with 350k inserts/s of total capacity and a 5 s SLO, a single post's fan-out must be under ~100k to leave headroom, so thresholds of 10k to 100k followers are typical; measure the follower distribution (`sdm gen graph --followee-skew`) to see how many authors cross it.

Read path for hybrid: take the cached timeline (IDs), fetch the recent posts list for each celebrity followed (bounded: a user following 30 celebrities does 30 cache reads in parallel), merge by post ID (time-ordered), hydrate the top 50 posts with one multiget, filter deleted and blocked. Cap the number of pulled celebrities per read and degrade to the most recently active.

**Write path details.** Fan-out workers consume `new-post` partitioned by author (preserves per-author order), read the author's followers in pages of ~1,000 and issue pipelined inserts to timeline shards (grouped by shard to cut round trips). Idempotent: an insert of an existing ID into a list is checked or deduped on read (`dedup` in the Rust example). Trimming keeps each timeline bounded. Unfollow and delete are handled lazily: filter at read time against current follows and `deleted`, and clean in the background, rather than rewriting millions of timelines.

**Cold start and cache loss.** A user not seen for 30 days has no timeline; build on demand by pulling recent posts from followed authors (bounded to e.g. 200 authors x 20 posts) and write it back. After a cache cluster loss, every active user rebuilds simultaneously: 100k/s reads each costing 200 lookups is 20M lookups/s. Mitigate with rebuild rate limiting, serving a degraded (smaller) feed, and a persisted snapshot or replica.

**Ranking hook.** If ranking is added, timelines hold candidates (IDs) and the ranker scores a few hundred at read time; push vs pull still decides candidate generation.

### 5.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Fan-out queue lag | New posts invisible for minutes | Consumer lag, post-to-visible latency SLI | Priority lanes (small authors first), autoscale workers, shed inactive followers first |
| Timeline shard loss | Users on shard see empty/stale feed | Cache miss ratio | Replica; degraded rebuild path with rate limit |
| Celebrity post storm (several at once) | Hot keys in celebrity cache | Per-key QPS | Replicate celebrity list in all cache shards or in-process L1 (TTL 1-2 s) |
| Graph store hot partition | Fan-out workers slow for one author | Per-partition latency | Cache follower pages; paginate with snapshots |
| Duplicate fan-out after retry | Same post twice | Duplicate rate on read | Idempotent insert; dedup in merge |
| Deleted post still shown | Trust/legal | Reports | Read-time tombstone check; purge queue |

### 5.8 Capacity plan

Fan-out workers sized for peak 350k inserts/s with 2x headroom: if a worker sustains ~10k inserts/s (pipelined), ~70 workers. Timeline cache ~80 nodes (64 GB) plus replicas. Feed API at 100k/s peak, ~3k/s per instance after cache = ~40 instances. Revisit the celebrity threshold quarterly: it moves as the follower distribution drifts.

### 5.9 Trade-offs and rejected alternatives

Pure push: rejected for the burst and wasted-write reasons above. Pure pull: rejected because feed load p99 is the max of ~200 lookups; with each lookup having p99 of 5 ms, P(at least one exceeds 5 ms) = 1 - 0.99^200 = 87%, so the *median* feed load sees a tail event (tail-at-scale argument). Storing full post bodies in timelines: rejected (edits and deletes would need rewriting every copy).

### 5.10 Evolution

Per-user adaptive strategy (push only for followers active in the last N days), ranking service, multi-region timelines with async replication, a mixed model for "close friends".

### 5.11 Variations

1. **Ranked feed instead of chronological.** Timelines become candidate sets with bounded staleness; add feature fetches and a scoring service within the 200 ms budget; cache scores per (user, post) briefly. Pagination by cursor now needs a stable ranked snapshot (store the ranked list for a session).
2. **Followers see posts only if they are "close" (private accounts, groups).** Authorization is checked at read time per post (visibility changes must apply to already-fanned-out entries); avoid copying private content into shared caches.
3. **Edits and deletes must propagate within 1 s.** The lazy read-time filter already covers delete; edits require bodies fetched at hydrate time (never embedded), and a short TTL on the hydrated post cache plus invalidation events.

### 5.12 Lab spec (lab 15a.4)

Generate: `sdm gen graph --users 1m --avg-follows 100 --followee-skew zipf:1.1 --seed 41 --out graph.csv`. Compute the in-degree distribution (language of your choice or SQL via `COPY` into Postgres): top 10 accounts, the fraction of edges owned by the top 0.1%, and the number of authors above thresholds 1k/10k/100k. Simulate fan-out: for each of 1M synthetic posts (authors drawn proportional to activity, uniformly random or correlated with followers), count timeline inserts under pure push and hybrid at several thresholds; plot inserts vs threshold. Measure the maximum single-post fan-out. Expected: a heavy tail where a tiny fraction of authors accounts for a large share of total pushes, and hybrid at 10k cutting total inserts by a large factor (the exact factor depends on skew). Break it: replay a trace (`sdm gen trace --kind feed --rate-per-sec 500 --duration 60s`) while one celebrity posts and watch post-visibility lag under pure push.

### 5.13 Build spec

Services: post, follow, feed. Dataset: 100k users, 10M follow edges from `gen graph`. Acceptance: feed p99 < 100 ms at 1,000 reads/s; post-to-visible p99 < 3 s at 100 posts/s; with a celebrity of 50k followers posting, other users' visibility p99 stays under 5 s (hybrid mode on) and exceeds it with hybrid off (demonstrate); deleting a post removes it from all feeds within 1 s; pagination yields no duplicates or gaps across 1,000 concurrent posts.

**Rubric focus:** write-amplification numbers, the pull-vs-push argument beyond "celebrities are big", tail-at-scale computation, cold start thundering herd.

---

## 6. Design 5: Chat with presence and delivery receipts

### 6.1 Requirements

1:1 and group chats (up to 1,000 members), message history, delivery receipts (sent, delivered, read), presence (online, last seen), multi-device, offline delivery via push. Targets: online-to-online delivery p99 < 300 ms; per-conversation ordering guaranteed and identical for all members; no message loss after server ack; at-least-once delivery with client-side dedup yielding exactly-once experience. Non-goals: end-to-end encryption design (affects server features like search, so noted in evolution), media.

### 6.2 Estimation

- 100M DAU, 40 sent messages/user/day = 4B messages/day = 46k/s avg, ~140k/s peak. Group fan-out raises delivered messages: say average recipient count 4: 560k deliveries/s peak.
- Concurrent connections: 30% of DAU at peak = 30M WebSockets. If one gateway holds ~250k connections (approximate; kernel and memory tuning: file descriptors, ~10-20 KB/connection => 2.5-5 GB), you need 120 gateways; plan 180 (headroom for reconnect storms).
- Heartbeats: 30 s interval x 30M = 1M/s. This is the hidden cost of presence: batch heartbeats per gateway and refresh a presence TTL in bulk, not per message.
- Storage: 4B x (body ~100 B avg + ~100 B metadata) = 800 GB/day, 290 TB/year, x3 replicas = ~870 TB/year.
- Receipts: if stored per message per recipient, they cost as much as messages; use watermarks (below).

### 6.3 API

```
WS /v1/connect  -- frames:
  C->S {type:"send", conv:"c1", client_msg_id:"uuid", body:"..."}
  S->C {type:"ack",  client_msg_id:"uuid", conv:"c1", seq:1042}          # persisted, ordered
  S->C {type:"msg",  conv:"c1", seq:1042, sender:7, body:"..."}
  C->S {type:"delivered", conv:"c1", upto:1042}
  C->S {type:"read",      conv:"c1", upto:1042}
  S->C {type:"receipt", conv:"c1", user:9, kind:"read", upto:1042}
GET /v1/conversations/{id}/messages?after_seq=1000&limit=100   # sync after reconnect
```

### 6.4 Data model

```mermaid
erDiagram
    USER ||--o{ MEMBERSHIP : joins
    CONVERSATION ||--o{ MEMBERSHIP : has
    CONVERSATION ||--o{ MESSAGE : contains
    USER ||--o{ MESSAGE : sends
    USER ||--o{ DEVICE : owns
    USER {
        bigint user_id PK
        text display_name
    }
    CONVERSATION {
        bigint conv_id PK
        text kind
        bigint last_seq
    }
    MEMBERSHIP {
        bigint conv_id PK
        bigint user_id PK
        bigint delivered_upto
        bigint read_upto
    }
    MESSAGE {
        bigint conv_id PK
        bigint seq PK
        bigint sender_id FK
        uuid client_msg_id
        text body
        timestamptz created_at
    }
    DEVICE {
        bigint device_id PK
        bigint user_id FK
        text push_token
    }
```

`MESSAGE` is partitioned by `conv_id` and clustered by `seq` so history of one conversation is a sequential read. Very active conversations need a time bucket in the partition key (e.g., `(conv_id, bucket)`) to bound partition size; Discord has publicly described exactly this for its Cassandra-based message store (and later migration to ScyllaDB). Receipts are two integers per member, not rows per message.

### 6.5 Architecture

```mermaid
flowchart LR
    D[Device] <-->|WebSocket| GW[Gateway fleet, stateful]
    GW --> SR[(Session registry: user -> gateway, TTL)]
    GW --> MS[Message service, owner per conv]
    MS --> LOG[(Message store)]
    MS --> RT[Router]
    RT --> SR
    RT -->|online| GW
    RT -->|offline| PN[Notification service]
    MS --> RC[(Receipt/watermark store)]
    GW --> PR[(Presence: TTL keys)]
```

```mermaid
sequenceDiagram
    participant A as Alice device
    participant G1 as Gateway 1
    participant M as Message service (owner of conv)
    participant G2 as Gateway 2
    participant B as Bob device
    A->>G1: send(client_msg_id, body)
    G1->>M: append(conv, msg)
    M->>M: assign seq = last_seq+1, persist (quorum)
    M-->>G1: ack(seq)
    G1-->>A: ack(seq)   (single tick: sent)
    M->>G2: deliver(conv, seq) via session registry
    G2->>B: msg(seq)
    B->>G2: delivered(upto=seq)
    G2->>M: update delivered_upto
    M->>G1: receipt(delivered)
    G1-->>A: receipt (double tick: delivered)
```

### 6.6 Deep dives

**Ordering.** Wall clocks on devices and gateways cannot order messages (skew tens of ms or more; devices lie). One sequencer per conversation assigns a dense integer `seq`. Implement by partitioning conversations over message-service instances by `hash(conv_id)` with leader-per-partition (Kafka partition, or a Raft group, or a lease-based owner); `seq` assignment is then a local counter persisted with the message. Dense seq gives free gap detection: a client that sees 1042 after 1040 knows 1041 is missing and fetches it. Failover: the new owner must start from the persisted maximum seq; fencing tokens (epoch) prevent a zombie old owner from assigning duplicate seqs.

**Delivery guarantees.** The client sends with a `client_msg_id`; the server dedups (conv, client_msg_id) so retries after a lost ack cannot duplicate. The server delivers at-least-once (resend until `delivered` watermark advances); the client dedups by `seq`. Offline: route to push (design 6) and on reconnect the client sends its per-conversation cursor (`after_seq`) and the server streams the gap. The source of truth is the message log, never the connection: a WebSocket write is an optimization.

**Receipts via watermarks.** Storing one receipt row per (message, recipient) multiplies write volume by the group size. Store `delivered_upto` and `read_upto` per member; a read event is "user U read up to seq S", one small write regardless of how many messages that covers. In a group of 1,000 do not push every read receipt to every member: aggregate server-side (count, or show only to the sender for the sender's own messages), and cap group receipts to small groups.

**Presence.** Presence is high volume and low value; design to degrade. Online = a key `presence:{user}` with TTL 90 s refreshed by gateway heartbeat batches every 30 s. Lost heartbeat (crash) expires naturally; an explicit disconnect deletes it. Debounce flapping (mobile connections reconnect constantly): only publish "offline" after the TTL, not on socket close. Do not fan out presence changes to all contacts (a user with 500 contacts flapping 20 times/day is 10k notifications); subscribe only the viewers currently looking at that user's chat or contact list and pull on open. `last_seen` is a coarse timestamp updated at most once per minute.

**Fan-out for groups.** Small groups (up to ~100): the message service writes one copy to the log and the router looks up each member's gateway and pushes. Large channels (thousands): do not push to every member; push a lightweight "new message in conv" notification to online members who are subscribed (viewing) and let others sync lazily. Same push/pull reasoning as design 4.

**Gateway failure and reconnect storms.** A gateway with 250k connections dying causes 250k clients to reconnect within seconds: each reconnect requires authentication, session registry write, and a sync read. Use exponential backoff with full jitter on the client (reconnect delay uniform over `[0, min(cap, base x 2^n)]`), connection admission limits per gateway, and a cheap path for "sync with nothing new".

### 6.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Gateway crash | 250k disconnects, stale session registry | Connection count drop, registry TTL | Client jittered reconnect; registry entries expire; router treats failed delivery as offline and falls back to push + sync |
| Message-service owner failover | Brief send latency, risk of duplicate seq | Seq gap/duplicate checks | Epoch fencing; persist-before-ack |
| Store partition hot (viral group) | Elevated write latency for one conv | Per-partition metrics | Time-bucketed partition keys; per-conversation rate limit (design 2) |
| Presence store outage | Everyone shows offline | Presence error rate | Degrade: show nothing rather than wrong; chat still works |
| Duplicate delivery after retry | User sees message twice | Client dedup counter | Client dedup by (conv, seq) |
| Split brain on conv ownership | Two seq sequences for one conv | Unique constraint (conv_id, seq) violation | Store-enforced uniqueness is the last line of defense |

### 6.8 Capacity plan

180 gateways (target 60% of 250k connections at peak). Message service: 140k writes/s peak, each ~1 ms of CPU and one quorum write: ~60 instances plus store: 140k x 200 B = 28 MB/s raw, x3 replicas, trivial for bandwidth, the constraint is IOPS and partition count; start with ~60 store nodes. Presence cluster handles 1M TTL refreshes/s: batch to 1k/s bulk operations x 1,000 entries. Watch: gateways' memory per connection, file descriptor limits, GC/allocator behavior at 250k connections (approximate figures, measure).

### 6.9 Trade-offs and rejected alternatives

HTTP long polling instead of WebSocket: simpler through proxies, 2-3x the request volume and higher latency; acceptable fallback. Server-sent events: one-directional, fine for receipts and presence if sends use HTTP POST. Storing per-recipient inbox copies for all groups (fan-out on write): reads are trivial, writes multiply by group size; chosen only for small groups. A pure database as the router (poll for new rows): rejected for latency and load.

### 6.10 Evolution

End-to-end encryption moves content opaque to the server: server-side search and spam filtering must move to the client or use metadata only; per-device sequence cursors become per-device keys. Multi-region: conversation home region, with replication for failover; accept cross-region latency for conversations spanning regions.

### 6.11 Variations

1. **Messages must be unsendable/editable.** Add an `edit_seq` or version on messages and new event types in the same per-conversation sequence so all devices converge; deletes become tombstones in the log (retained for sync).
2. **Channels with 1M members (broadcast).** Switch to pull/lazy fan-out: members subscribe on open, receive a pointer, and sync from a cached recent-window; no receipts, approximate counts; rate-limit posters.
3. **Strict "exactly once, no loss even if datacenter dies".** Synchronous cross-region replication before ack (adds a cross-region RTT, ~tens of ms, to send latency) or accept an RPO of seconds with async replication; state the trade-off explicitly.

### 6.12 Lab spec (lab 15a.5)

Generate conversations and traffic: `sdm gen messages --rooms 100k --users 1m --room-skew zipf:1.1 --count 20m --seed 51 --out msgs.csv` and `sdm gen trace --kind chat --rate-per-sec 2000 --duration 120s --seed 52`. Load history into your store; verify per-room `seq` density and ordering; measure the largest rooms' share of messages (hot partition). Then use `sdm load tcp --addr HOST:PORT --payload-file F` against your gateway echo path to find its connection/throughput ceiling, and kill a gateway with `sdm proxy` faults (`refuse` and `blackhole`) to observe reconnect behavior. Expected: Zipf skew puts a disproportionate share of messages in a small set of rooms; the room with the maximum load defines your partition-splitting need.

### 6.13 Build spec

A WebSocket or long-poll chat server (any language) with the frames above. Acceptance: 5,000 concurrent clients, 500 msgs/s, p99 send-to-deliver < 200 ms; kill the server mid-run and restart: after reconnect every client's local log equals the server log for all conversations (compare checksums via `sdm util checksum` of exported rows); duplicate `send` with the same `client_msg_id` yields one stored message; receipts: after Bob reads up to seq S, Alice observes `read upto S` within 500 ms; presence flips to offline within 90 s of killing a client without a clean close.

**Rubric focus:** per-conversation sequencer with fencing, watermark receipts, presence fan-out restraint, reconnect storm math.

---

## 7. Design 6: Notification system (push, email, SMS)

### 7.1 Requirements

Services submit notifications (`user, template, channel preferences, priority, dedup key`); the system delivers via push (APNs, FCM), email, SMS, honoring user preferences, quiet hours, per-user frequency caps, and provider limits. Targets: critical/OTP p99 < 5 s end to end regardless of load; transactional p99 < 60 s; marketing paced and completes within its window; no duplicates for the same dedup key; at-least-once delivery attempt with bounded retries; auditability (what was sent, status).

### 7.2 Estimation

- 1B notifications/day = 11.6k/s avg. A marketing campaign of 50M pushes in 10 min = 83k/s, several times the steady rate; this campaign is the capacity driver, not the average.
- Per notification: 1 request record (~500 B) + status events (~3 x 100 B) = ~1 KB; 1 TB/day, retain 30 days hot = 30 TB (approximate); archive beyond.
- Provider limits are external ceilings: APNs and FCM accept high concurrency over HTTP/2 connections but throttle abusive senders; SMS aggregators impose messages-per-second per sender number (often single digits to hundreds per second per number, approximate; check the vendor). So the **SMS egress rate is an input, not an output**: 50M SMS at 100/s would take 5.8 days, which means large SMS campaigns need many sender IDs or are infeasible (this changes product decisions).
- Dedup store: 1B keys/day x 24 h TTL x ~80 B = ~80 GB.

### 7.3 API

```
POST /v1/notifications  Idempotency-Key: <dedup key>
   {user_id, template, params, channels:["push","email"], priority:"critical|transactional|bulk",
    collapse_key?, expires_at?, schedule_at?}
  -> 202 {notification_id} | 200 {notification_id, deduplicated:true}
GET  /v1/notifications/{id}  -> status per channel: queued|sent|delivered|failed|suppressed(reason)
PUT  /v1/users/{id}/preferences
```

202 means durably accepted, not delivered. Delivery status comes from provider callbacks/receipts.

### 7.4 Data model

```mermaid
erDiagram
    USER ||--o{ DEVICE_TOKEN : registers
    USER ||--|| PREFERENCE : has
    USER ||--o{ NOTIFICATION : receives
    NOTIFICATION ||--|{ DELIVERY_ATTEMPT : "tried via"
    TEMPLATE ||--o{ NOTIFICATION : renders
    USER {
        bigint user_id PK
        text email
        text phone
        text timezone
    }
    DEVICE_TOKEN {
        bigint user_id PK
        text token PK
        text platform
        timestamptz last_seen
    }
    PREFERENCE {
        bigint user_id PK
        jsonb channels
        time quiet_start
        time quiet_end
    }
    TEMPLATE {
        text template_id PK
        int version
        text body
    }
    NOTIFICATION {
        uuid notification_id PK
        text dedup_key
        bigint user_id FK
        text template_id FK
        text priority
        timestamptz created_at
        timestamptz expires_at
    }
    DELIVERY_ATTEMPT {
        uuid notification_id PK
        text channel PK
        int attempt PK
        text provider
        text status
        timestamptz ts
    }
```

### 7.5 Architecture

```mermaid
flowchart LR
    S[Producers] --> I[Intake API: validate, dedup, persist]
    I --> DD[(Dedup: SET NX + TTL)]
    I --> DB[(Notification store)]
    I --> QC[[Queue: critical]]
    I --> QT[[Queue: transactional]]
    I --> QB[[Queue: bulk, paced]]
    QC --> W[Channel workers: pref check, quiet hours, freq cap, render]
    QT --> W
    QB --> W
    W --> RL[Per-user and per-provider rate limiters]
    RL --> PA[Push adapter APNs/FCM]
    RL --> EA[Email adapter]
    RL --> SA[SMS adapter, provider A/B]
    PA & EA & SA --> CB{Circuit breaker + retry}
    CB --> DLQ[[Dead-letter]]
    PV[Provider callbacks] --> I2[Status ingest] --> DB
```

### 7.6 Deep dives

**Prioritization without starvation or head-of-line blocking.** A single FIFO queue lets a 50M bulk campaign delay an OTP by tens of minutes: 50M items at 83k/s = 10 min of queue ahead of the OTP. Use physically separate queues (topics) and worker pools per priority, with a reserved capacity for critical that bulk cannot take. Within shared pools use weighted fair scheduling (e.g., 70/25/5 weighted round-robin) so bulk makes progress when critical is idle but never blocks. Bulk is *paced* at intake by a per-campaign token bucket (design 2) sized to the provider budget, not dumped on the queue; this also bounds queue depth and memory.

**Deduplication.** Producers retry, so intake must be idempotent: `SET dedup:{key} id NX EX 86400` is one atomic Redis op; if it exists, return the original notification id. TTL defines the dedup window; document it (a retry after 25 h duplicates). Race between the dedup `SET` and the durable write: if the process crashes between them the key exists without a record, causing suppression of a never-persisted notification. Fix: write the notification to the durable store first with a unique constraint on `dedup_key` (the store is the source of truth; Redis is a fast pre-filter), or set the Redis key with a short "pending" value and promote it after persistence. Downstream, delivery is at-least-once: a worker crash after the provider accepts but before the status write retries and duplicates. Reduce with provider-side idempotency where it exists and with `collapse_key`: FCM `collapse_key` and APNs `apns-collapse-id` let the provider replace an undelivered earlier notification with the same key, which also suits "3 new messages" style updates.

**Frequency capping and preferences.** Per-user caps (e.g., max 3 marketing/day) use per-user counters keyed by (user, category, day) with TTL; evaluated in the worker after preference checks; a suppressed notification is recorded with a reason (auditable). Quiet hours depend on the user's time zone, requiring a scheduler: deferred notifications sit in a delay queue keyed by release time (sorted set or a time-bucketed topic); a 9:00 local-time campaign spans 24+ hours across time zones, which also smooths load.

**Retries, circuit breakers, failover.** Retry transient failures (5xx, timeouts, 429) with exponential backoff and full jitter; never retry permanent failures. APNs returns 410 for an unregistered device token and FCM returns an UNREGISTERED/NOT_FOUND error: delete the token. Bound retries by `expires_at` (a 2-hour-old OTP is worse than none). Per-provider circuit breaker: when failures exceed a threshold in a window (e.g., > 50% over 30 s with minimum volume) stop calling, fail fast, route to a secondary provider if configured (SMS A to B). Failover can cause duplicates (provider A accepted but timed out); for OTP that is harmless, for marketing suppress failover.

**Channel escalation.** Optionally push first, then email/SMS if undelivered after T seconds (requires delivery receipts, available for SMS via provider callbacks, for push only partially). Cost-aware: SMS is the most expensive channel (~cents per message, approximate), so escalate only for critical.

### 7.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Provider outage (SMS A) | Rising timeouts, queue growth | Breaker state, queue age | Breaker + secondary provider; queue age SLO alert |
| Queue backlog in bulk | Campaign overruns window | Oldest message age | Pace at intake; scale bulk workers only to the provider budget |
| Poison message (template error) | Worker crash loop | Redelivery count | Max attempts, DLQ, per-template error budget |
| Dedup store down | Duplicates or intake errors | Error rate | Fall back to DB unique constraint (slower, correct) |
| Retry storm after outage | Provider rate-limits us (429) | 429 rate | Jitter, token bucket per provider, honor Retry-After |
| Stale device tokens | High failure rate for push | Per-error-code counts | Delete on 410/UNREGISTERED |
| Time-zone bug | 3 am marketing | Delivery-hour histogram | Test with fixed-zone datasets |

### 7.8 Capacity plan

Critical pool: sized for 5k/s with 4x headroom regardless of bulk. Bulk pool: 83k/s peak campaign needs, if a worker sustains ~2k/s of outbound HTTP/2 requests (approximate), ~45 workers, run 60. Kafka (or Redpanda) partitions: at least the max consumer parallelism (e.g., 96). Notification store: 1 TB/day, partitioned by day with 30-day retention (drop partitions, not DELETE).

### 7.9 Trade-offs and rejected alternatives

One generic queue with a priority field: rejected, most queues do not preempt and sorting by priority costs throughput. DB-polling as the queue: acceptable up to ~1-2k/s with `SELECT ... FOR UPDATE SKIP LOCKED`, rejected beyond that. Synchronous send in the producer's request path: rejected (couples every producer's availability to providers). Exactly-once delivery: impossible against external providers; design for at-least-once plus dedup.

### 7.10 Evolution

Template management and localization, A/B experiments, smart send-time optimization, in-app inbox as a fourth channel (reuses design 5's delivery), compliance (consent records, unsubscribe lists, SMS regional rules).

### 7.11 Variations

1. **Strict regulatory opt-out (must stop within 1 minute).** Preferences become a strongly consistent, cached-with-invalidation read at send time; the cache TTL becomes the bound, so use event-driven invalidation plus a short TTL, and check again immediately before the provider call (not only at intake) for scheduled sends.
2. **Real-time alerts (monitoring pages) with 99.99% delivery.** Multi-provider parallel send (accept duplicates), acknowledgement-based escalation, no marketing queue sharing infrastructure at all (separate cluster, not just separate queue).
3. **Per-tenant isolation (B2B platform).** Add tenant to every rate limiter key and queue partition; weighted fair share per tenant so one customer's spike does not consume provider budget; per-tenant quotas and cost accounting.

### 7.12 Lab spec (lab 15a.6)

Use `sdm backend` as a fake provider: start `sdm backend --port 9101 --name sms-a` and set `POST /__admin/config {"latency_ms":{"dist":"lognormal","mean":150,"p99_factor":5},"max_concurrent":50,"queue_len":100}`. Run Redpanda (`kafka.yml`). Your workers consume and call the provider. Drive intake with `sdm load http --rps-profile "0s:200,30s:5000,60s:200" --duration 90s --body-file n.json --method POST` including a fraction of high-priority requests (header or path). Measure critical-path p99 during the bulk surge (expected: stays under 5 s with separate queues; degrades to minutes with a single FIFO; try both). Break it: set `error_rate` 0.5 then `fail_mode` `hang` on the provider and observe breaker behavior, retry counts, and whether failover to a second backend (`--port 9102`) engages. Duplicate test: send each request twice with the same `Idempotency-Key` and verify one delivery.

### 7.13 Build spec

Intake + 3 queues + workers + a fake provider. Acceptance: with 5,000 notifications/s of bulk offered for 60 s plus 50/s critical, critical p99 < 3 s and zero critical drops; 10,000 duplicate submissions (same keys) yield exactly 10,000 deliveries total, not 20,000; with provider error rate at 50% for 30 s, the breaker opens within 10 s, queue age stays bounded, and no notification is lost after recovery (delivered + DLQ'd + suppressed = accepted); per-user cap of 3/day enforced across 10,000 attempts for 100 users.

**Rubric focus:** head-of-line blocking arithmetic, dedup race and TTL window, retry/jitter/breaker mechanism, provider-limit-driven capacity.

---

## 8. Design 7: Unique ID generator

### 8.1 Requirements

Generate 64-bit (or 128-bit) IDs that are unique across all nodes and roughly time-sortable (useful for pagination, B-tree locality, and debugging). Targets: 100k IDs/s across the fleet (design for 4M/s per node ceiling), added latency < 1 ms (ideally in-process), no single point of failure, survive clock problems without issuing duplicates. Non-goals: strictly gap-free sequences (invoices need a different mechanism), strict global causal order.

### 8.2 Estimation

- 100k IDs/s fleet-wide; at 100 nodes that is 1k/s/node, far below the 4,096 per ms (4.096M/s) per-node Snowflake ceiling.
- Snowflake layout: 1 sign bit (0) + 41 bits time + 10 bits node + 12 bits sequence. 2^41 ms = 2.2 x 10^12 ms = ~69.7 years from the custom epoch. 10 bits = 1,024 nodes. 12 bits = 4,096 IDs/ms/node.
- Trade bit allocations by need: more nodes (e.g., 13 bits as Instagram described for logical shards) means a smaller sequence (10 bits = 1,024/ms/node).
- UUIDv7 (RFC 9562, 2024): 48-bit Unix-ms timestamp, 4-bit version, 12 bits rand_a, 2-bit variant, 62 bits rand_b = 128 bits with 74 random bits per ms (rand_a may be used as a counter). Same-ms collision probability between two random IDs is 2^-74 per pair; n IDs in one ms collide with probability about n^2 / 2^75, negligible.
- UUIDv4 has 122 random bits: 50% collision after ~2^61 = 2.3 x 10^18 IDs. Not a uniqueness risk; the cost is index locality.

### 8.3 API

```
GET /v1/ids?count=100 -> {ids:[...]}          # service form; most deployments embed the generator as a library
```

### 8.4 Data model

```mermaid
erDiagram
    WORKER_LEASE ||--o{ ID_BLOCK : issues
    WORKER_LEASE {
        int worker_id PK
        text holder
        timestamptz lease_expires_at
        bigint epoch
        bigint last_timestamp_ms
    }
    ID_BLOCK {
        bigint range_start PK
        bigint range_end
        int worker_id FK
    }
```

The service has almost no data; the one piece of state that matters is the unique worker-id lease and the persisted last timestamp.

### 8.5 Architecture

```mermaid
flowchart LR
    APP[Application process] -->|library call, no network| GEN[Snowflake generator: time|worker|seq]
    GEN --> CLK[Clock source]
    BOOT[Startup] --> LS[(Lease store: etcd / ZooKeeper / DB)]
    LS -->|worker_id + fencing epoch| GEN
    GEN -.persist last_ts every 1s.-> DISK[(Local disk / lease row)]
```

### 8.6 Deep dives

**Option comparison.**

| Scheme | Size | Sortable | Coordination | Index locality | Notes |
|---|---|---|---|---|---|
| DB auto-increment | 8 B | exact | the DB (single writer) | excellent | Bottleneck and SPOF; leaks volume |
| Ticket server (Flickr) | 8 B | roughly | 2 MySQL servers, odd/even increments | good | Simple; extra network hop |
| Block leasing | 8 B | per-block | coordinator once per block | good | Wasted ids on crash; no time info |
| UUIDv4 | 16 B | no | none | poor (random inserts) | B-tree page splits, working set = whole index, larger WAL from full-page images after checkpoints |
| UUIDv7 / ULID | 16 B | by ms | none | good | ULID: 48-bit time + 80 random; no node id needed |
| Snowflake | 8 B | by ms (skew-limited) | worker id assignment | good | Clock dependency; fits `bigint` |

**Clock problems (the actual hard part).**

1. *Backward step.* NTP can step the clock back (large offsets) or slew (adjust rate, never backward; chrony and ntpd slew small offsets and step beyond a threshold). A VM resume or live migration can jump the clock. If `now < last_ts` and you proceed you can reissue an ID from an earlier ms with a repeated sequence: duplicate IDs. Policy: small regression (<= ~5 ms) wait; larger regression refuse and alert or use the "last timestamp + 1" borrowing approach; never go backward. The Rust example implements wait-or-error.
2. *Restart.* After a crash the process forgets `last_ts`. If the clock is behind the pre-crash value (restart within a stepped-back window), duplicates are possible. Persist `last_ts` (to disk or the lease row) at intervals (e.g., 1 s) and on start wait until `now > persisted`.
3. *Leap seconds.* A leap second can show as repeated or smeared time depending on the time source; large operators smear it over hours (Google and AWS publish smeared time); mixing smeared and non-smeared NTP sources in one fleet creates ~0.5 s disagreements. Use one source type.
4. *Worker ID reuse.* Two live processes with the same worker id produce duplicates with probability near 1 whenever they issue in the same ms with the same sequence. Container orchestrators restart pods with the same ordinal and, during network partitions, can run two replicas. Assign worker ids with a **lease with TTL and fencing epoch** (etcd lease, ZooKeeper ephemeral node, or a DB row with expiry); the holder stops issuing if it cannot renew before `lease_expires_at - margin`. Counter-example: assigning worker id from hostname hash with 10 bits and 200 hosts collides with probability about 1 - e^(-200^2 / (2 x 1024)) = ~99.999999%. Birthday paradox again.
5. *Skew across nodes.* IDs sort by time only up to cross-node skew (NTP typically keeps datacenter hosts within a few ms to tens of ms, approximate). Snowflake IDs are k-sorted, not causally ordered: A can create an object, send a message that triggers B to create another, and B's ID is smaller if B's clock lags. Do not use them to decide "happened-before"; use them for pagination and coarse order. For causality use logical clocks (Lamport, hybrid logical clocks) or a consensus-backed sequence, or a TrueTime-like bounded-uncertainty clock (Spanner, Corbett et al. 2012, waits out the uncertainty interval).

**Sequence overflow.** Over 4,096 IDs requested in one ms: wait for the next ms (adds up to 1 ms latency), which caps per-node throughput; shard by more workers per process (give each thread a worker id) if more is needed.

**Randomized ID leakage.** Time-ordered IDs reveal creation time and, with sequential counters, volume. If exposure matters (public URLs), expose an encrypted or hashed external form and keep the ordered ID internal.

### 8.7 Failure analysis

| Failure | Symptom | Detection | Mitigation |
|---|---|---|---|
| Clock steps back 200 ms | Generator refuses (error) | Regression counter, error rate | Fail the request, fall back to another generator instance; alert; fix NTP |
| Duplicate worker id (two pods) | Unique constraint violations on insert | DB duplicate-key errors | Lease + fencing; monitor lease holder count |
| Lease store outage | New processes cannot start | Startup failures | Running processes continue until their lease expires; set lease TTL much longer than expected outages (e.g., 1 h with renewal) |
| Sequence exhaustion | Latency spikes at ms boundaries | Per-ms issue histogram | More worker ids or fewer bits for time |
| Epoch rollover (year ~70) | IDs go negative/wrap | Calendar | Choose custom epoch at launch; document the expiry; plan 128-bit migration |
| Clock jumps forward 1 day | Ids with future time, then regress after correction | Skew alert | Reject if `now > wall_estimate + bound`; restart after correction waits out persisted ts |

### 8.8 Capacity plan

Nothing to scale: in-process generation costs tens of nanoseconds (measure). Plan the worker-id space (1,024 total), the lease store (a 3-node etcd handles lease renewals for thousands of clients), and the epoch lifetime (decades). Alert when allocated worker ids exceed 70% of the space.

### 8.9 Trade-offs and rejected alternatives

A central ID service with Snowflake: simpler governance, but a network hop (~0.5 ms) on every create and a new SPOF; rejected unless clients cannot hold a lease. UUIDv4 primary keys: rejected for large B-tree tables because of locality, accepted for low-volume tables or where unguessability matters and IDs are not clustered. Random 64-bit IDs: collision probability over n = 10^9 IDs is n^2 / 2^65 = ~2.7%, too high; at 10^7, 0.0003%, acceptable only with a unique constraint and retry.

### 8.10 Evolution

Migrate to 128-bit IDs (UUIDv7) when node count or lifetime exceeds the 64-bit layout; support both during migration by storing as `bigint` plus `uuid` columns in transition; adopt hybrid logical clocks if causal order matters.

### 8.11 Variations

1. **IDs must be causally ordered across services.** Snowflake is insufficient. Use a hybrid logical clock (max of wall clock and last seen + counter, propagated on every message), or a consensus-backed timestamp oracle (batches of timestamps allocated by a replicated leader, as in Percolator-style systems), accepting a network hop.
2. **IDs must be unguessable and unordered (security tokens).** Use 128 random bits from a CSPRNG (UUIDv4) and a separate sortable internal key. Never derive security tokens from a Snowflake.
3. **Gap-free, strictly increasing per-tenant invoice numbers.** Needs a transactional counter row per tenant (`UPDATE ... SET n = n + 1 RETURNING n` inside the business transaction), which serializes writers per tenant at roughly 1/(commit latency) per second (e.g., ~500/s at 2 ms commits). Gaps from rollbacks are avoided only because the increment commits atomically with the invoice.

### 8.12 Lab spec (lab 15a.7)

Stand up the generator behind HTTP (`GET /v1/ids?count=100`) and run with 8 instances (worker ids 0-7). Drive: `sdm load http --url http://localhost:PORT/v1/ids?count=100 --rps 2000 --duration 60s --out ids_run.json`, collect all returned IDs into a file, then check uniqueness: `sort -n ids.txt | uniq -d | wc -l` must be 0. Verify near-sortability: compute the fraction of adjacent pairs (by arrival order) that are inverted; with a single node it must be 0. Break it: (1) start two instances with the same worker id and show duplicates; (2) add a hidden admin endpoint or flag to your service to skew its clock back by 20 ms and show the generator's policy; (3) restart an instance within the same ms window with persisted timestamp disabled vs enabled. Index-locality experiment: insert 5M rows into Postgres with UUIDv4 vs time-ordered keys (`gen` the keys yourself) and compare insert time, table-and-index size, and `pg_stat_database` blocks read.

### 8.13 Build spec

Acceptance: 8 generator instances, 10M IDs total, zero duplicates; per-instance 200k IDs/s in-process (measure; `bigint` fits in 63 bits); worker-id lease prevents two concurrent holders of one id (test by pausing a process past its lease and verifying it stops issuing); injected backward clock of 3 ms is absorbed with no duplicate and no error, 50 ms yields an error and a metric; IDs generated in the same instant by different instances sort within one ms of true order.

**Rubric focus:** bit-budget arithmetic, five clock failure modes, worker-id collision math, k-sorted vs causal.

---

## 9. Cross-cutting patterns across the seven designs

| Pattern | Where it appeared | The rule |
|---|---|---|
| Idempotency keys | Shortener create, notifications, chat client_msg_id | Every retried mutation needs a key and a dedup window; document the window |
| Async off the critical path | Click events, fan-out, notification send | The user-visible operation must not depend on the slow/optional system |
| Hot key / skew | Viral link, tenant key, celebrity, big chat room | Uniform hashing balances keys, not load; Zipf is the default assumption |
| Bound everything | Timelines (800), retries, queue lengths, leases | Unbounded buffers convert overload into outage |
| Push vs pull by distribution tail | Feed, chat large groups, notifications scheduling | Choose by the tail of the distribution, not the mean |
| Leases and fencing | ID worker ids, chat conversation owner, limiter leases | Any "I own X" claim needs expiry plus a fencing epoch |
| State is a cache until proven otherwise | Limiter state, presence, timelines | Prefer reconstructible state; persist only the source of truth |
| Fail open vs closed as an explicit decision | Limiter, safe-browsing check, preference check | Decide per dependency, write it down |

---

## 10. Rust examples

All four compile with `rustc --edition 2024` (std only) and were run before inclusion. They show mechanism, not production code.

### 10.1 Base62 encoding and collision handling

Mechanism: derive a candidate code from `hash(url, salt)`, take it modulo 62^7, and insert conditionally; on conflict with a *different* URL, bump the salt. The store's `put_if_absent` models `INSERT ... ON CONFLICT DO NOTHING` followed by a read of the existing row. The `main` compares measured retries with the birthday estimate n^2/(2S): at width 4 (S = 62^4 = 14.8M) and n = 200k, expect ~1,350 collisions (measured ~1,456, same order since each retry can itself collide and the estimate counts pair collisions); at width 7 expect ~0. The hash here is FNV-1a for self-containment; a real service uses a keyed cryptographic hash (HMAC-SHA-256 truncated) so codes are not predictable.

```rust
use std::collections::HashMap;

const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// Encode `n` as base62, left-padded with '0' to `width`.
fn encode(mut n: u64, width: usize) -> String {
    let mut buf = Vec::new();
    while n > 0 {
        buf.push(ALPHABET[(n % 62) as usize]);
        n /= 62;
    }
    while buf.len() < width {
        buf.push(b'0');
    }
    buf.reverse();
    String::from_utf8(buf).unwrap()
}

/// FNV-1a 64 with a salt, a stand-in for a real hash (e.g. truncated SHA-256).
fn hash64(url: &str, salt: u32) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in salt.to_le_bytes().iter().chain(url.as_bytes()) {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}


struct Store {
    by_code: HashMap<String, String>,
}

impl Store {
    /// Atomic "insert if absent": models INSERT ... ON CONFLICT DO NOTHING.
    fn put_if_absent(&mut self, code: &str, url: &str) -> Result<(), &String> {
        match self.by_code.get(code) {
            Some(existing) if existing != url => Err(self.by_code.get(code).unwrap()),
            Some(_) => Ok(()),
            None => {
                self.by_code.insert(code.to_string(), url.to_string());
                Ok(())
            }
        }
    }
}

fn shorten(store: &mut Store, url: &str, width: u32) -> (String, u32) {
    let space = 62u64.pow(width);
    for attempt in 0.. {
        let code = encode(hash64(url, attempt) % space, width as usize);
        if store.put_if_absent(&code, url).is_ok() {
            return (code, attempt);
        }
    }
    unreachable!()
}

fn main() {
    assert_eq!(encode(0, 7), "0000000");
    assert_eq!(encode(61, 1), "z");
    assert_eq!(encode(62, 1), "10");
    println!("62^7 = {}", 62u64.pow(7));
    for width in [4u32, 7] {
        let mut store = Store { by_code: HashMap::new() };
        let (n, mut retries) = (200_000u64, 0u64);
        for i in 0..n {
            retries += shorten(&mut store, &format!("https://example.com/p/{i}"), width).1 as u64;
        }
        let space = 62f64.powi(width as i32);
        println!("width {width}: {n} urls, {retries} retries, birthday estimate ~{:.1}", (n as f64).powi(2) / (2.0 * space));
    }
}
```

### 10.2 Snowflake generator with clock-regression handling

The clock is a trait so the test can script regressions deterministically. Policy: regression up to 5 ms waits; larger returns an error; sequence exhaustion within a ms waits for the next ms. The layout is 41 + 10 + 12 bits after a custom epoch. The scripted test in `main` covers three IDs in one ms, a 3 ms backward step (absorbed), and a 50 ms step (rejected).

```rust
use std::time::{SystemTime, UNIX_EPOCH};

const EPOCH_MS: u64 = 1_700_000_000_000; // custom epoch (2023-11-14)
const NODE_BITS: u64 = 10;
const SEQ_BITS: u64 = 12;
const MAX_SEQ: u64 = (1 << SEQ_BITS) - 1;
const MAX_BACKWARD_WAIT_MS: u64 = 5;

trait Clock {
    fn now_ms(&mut self) -> u64;
}

struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&mut self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
    }
}

#[derive(Debug, PartialEq)]
enum IdError {
    ClockRegressed { by_ms: u64 },
}

struct Snowflake<C: Clock> {
    node: u64,
    last_ms: u64,
    seq: u64,
    clock: C,
}

impl<C: Clock> Snowflake<C> {
    fn new(node: u64, clock: C) -> Self {
        assert!(node < (1 << NODE_BITS));
        Snowflake { node, last_ms: 0, seq: 0, clock }
    }

    fn next(&mut self) -> Result<u64, IdError> {
        let mut now = self.clock.now_ms();
        if now < self.last_ms {
            let by = self.last_ms - now;
            if by > MAX_BACKWARD_WAIT_MS {
                return Err(IdError::ClockRegressed { by_ms: by });
            }
            // Small regression: spin until the clock catches up. Never reuse a past ms.
            while now < self.last_ms {
                now = self.clock.now_ms();
            }
        }
        if now == self.last_ms {
            self.seq = (self.seq + 1) & MAX_SEQ;
            if self.seq == 0 {
                // Sequence exhausted within this millisecond: wait for the next one.
                while now <= self.last_ms {
                    now = self.clock.now_ms();
                }
            }
        } else {
            self.seq = 0;
        }
        self.last_ms = now;
        Ok(((now - EPOCH_MS) << (NODE_BITS + SEQ_BITS)) | (self.node << SEQ_BITS) | self.seq)
    }
}

/// Scripted clock for tests: returns the given values, then increments by 1 forever.
struct Script(Vec<u64>, usize, u64);
impl Clock for Script {
    fn now_ms(&mut self) -> u64 {
        if self.1 < self.0.len() {
            self.1 += 1;
            self.2 = self.0[self.1 - 1];
        } else {
            self.2 += 1;
        }
        self.2
    }
}

fn main() {
    let t = EPOCH_MS + 1_000;
    // 3 IDs in the same ms, then a 3 ms regression, then a 50 ms regression.
    let mut g = Snowflake::new(7, Script(vec![t, t, t, t - 3, t + 1, t + 100, t + 50], 0, 0));
    let a = g.next().unwrap();
    let b = g.next().unwrap();
    let c = g.next().unwrap();
    assert!(a < b && b < c);
    let d = g.next().unwrap(); // clock says t-3: waits (script then increments) until > t
    assert!(c < d);
    let _e = g.next().unwrap(); // t+100
    let err = g.next(); // t+50 is 50 ms behind
    assert_eq!(err, Err(IdError::ClockRegressed { by_ms: 50 }));
    println!("a={a} b={b} c={c} d={d}");

    // Throughput with the real clock: at most 4096 per ms per node.
    let mut g = Snowflake::new(1, SystemClock);
    let start = SystemTime::now();
    let mut last = 0;
    for _ in 0..100_000 {
        let id = g.next().unwrap();
        assert!(id > last);
        last = id;
    }
    println!("100000 ids in {:?} (cap 4096/ms => >= 24 ms)", start.elapsed().unwrap());
    println!("max node-lifetime: {} years", (1u64 << 41) / (1000 * 3600 * 24 * 365));
}
```

### 10.3 Fan-out on write with a celebrity threshold

The simulation counts timeline insertions (write amplification) and merges pulled celebrity posts at read time. In `main` a celebrity with 20,000 followers posts once and produces zero fan-out writes, while the same post under pure push would cost 20,000. Note the merge relies on time-ordered post IDs (design 7) and de-duplicates.

```rust
use std::collections::{HashMap, VecDeque};

type User = u32;
const TIMELINE_CAP: usize = 800;
const CELEB_THRESHOLD: usize = 10_000;

struct Post { id: u64, author: User }

#[derive(Default)]
struct Feed {
    followers: HashMap<User, Vec<User>>,
    following: HashMap<User, Vec<User>>,
    timelines: HashMap<User, VecDeque<u64>>, // precomputed, newest at back
    by_author: HashMap<User, Vec<u64>>,      // author's own posts, oldest first
    posts: HashMap<u64, Post>,
    writes: u64, // timeline insertions (write amplification)
}

impl Feed {
    fn follow(&mut self, a: User, b: User) {
        self.followers.entry(b).or_default().push(a);
        self.following.entry(a).or_default().push(b);
    }

    fn is_celeb(&self, u: User) -> bool {
        self.followers.get(&u).map_or(0, |f| f.len()) >= CELEB_THRESHOLD
    }

    fn publish(&mut self, author: User, id: u64) {
        self.posts.insert(id, Post { id, author });
        self.by_author.entry(author).or_default().push(id);
        if self.is_celeb(author) {
            return; // hybrid: celebrities are pulled at read time
        }
        let fs = self.followers.get(&author).cloned().unwrap_or_default();
        for f in fs {
            let tl = self.timelines.entry(f).or_default();
            tl.push_back(id);
            if tl.len() > TIMELINE_CAP { tl.pop_front(); }
            self.writes += 1;
        }
    }

    /// Read: merge the precomputed timeline with recent posts of followed celebrities.
    fn read(&self, user: User, limit: usize) -> Vec<u64> {
        let mut ids: Vec<u64> = self.timelines.get(&user).map(|t| t.iter().copied().collect()).unwrap_or_default();
        for &f in self.following.get(&user).into_iter().flatten() {
            if self.is_celeb(f) {
                if let Some(p) = self.by_author.get(&f) {
                    ids.extend(p.iter().rev().take(limit));
                }
            }
        }
        ids.sort_unstable_by(|a, b| b.cmp(a)); // ids are time-ordered (Snowflake-like)
        ids.dedup();
        ids.truncate(limit);
        ids
    }
}

fn main() {
    let mut f = Feed::default();
    // user 0 is a celebrity with 20,000 followers; users 1..=20000 follow them and user 1 also follows 20001.
    for u in 1..=20_000u32 { f.follow(u, 0); }
    f.follow(1, 20_001);
    f.publish(20_001, 10);
    f.publish(0, 11);
    f.publish(20_001, 12);
    assert_eq!(f.writes, 2, "celebrity post must not fan out; ordinary author has 1 follower");
    assert_eq!(f.read(1, 10), vec![12, 11, 10]);
    assert_eq!(f.read(2, 10), vec![11]);
    println!("writes={} (pure push would have been {})", f.writes, 2 + 20_000);
    assert!(f.posts.values().all(|p| p.id > 0 && p.author <= 20_001));
}
```

### 10.4 Token bucket service core

Integer micro-token arithmetic avoids float drift; `now` is injected so the core is deterministic; elapsed time saturates at zero so a clock regression never mints tokens; the refill is capped at burst; `retry_after_ms` is computed from the shortfall. Wrap this in a mutex-sharded map (shard by key hash) for a single-node service, or reimplement the same formula in a Redis Lua script for the distributed version.

```rust
use std::collections::HashMap;

/// Integer token bucket in micro-tokens to avoid float drift.
/// rate: tokens per second, burst: capacity in tokens.
#[derive(Clone, Copy)]
struct Bucket {
    micro_tokens: u64,
    last_us: u64,
}

struct Limiter {
    rate: u64,
    burst: u64,
    buckets: HashMap<String, Bucket>,
}

#[derive(Debug, PartialEq)]
enum Decision {
    Allow { remaining: u64 },
    Deny { retry_after_ms: u64 },
}

const MICRO: u64 = 1_000_000;

impl Limiter {
    fn new(rate: u64, burst: u64) -> Self {
        Limiter { rate, burst, buckets: HashMap::new() }
    }

    /// `now_us` is injected so the core is deterministic and testable.
    fn check(&mut self, key: &str, cost: u64, now_us: u64) -> Decision {
        let cap = self.burst * MICRO;
        let b = self.buckets.entry(key.to_string()).or_insert(Bucket { micro_tokens: cap, last_us: now_us });
        let elapsed = now_us.saturating_sub(b.last_us); // tolerate clock going backwards
        // rate tokens/s == rate micro-tokens per microsecond
        b.micro_tokens = (b.micro_tokens + elapsed * self.rate).min(cap);
        b.last_us = b.last_us.max(now_us);
        let need = cost * MICRO;
        if b.micro_tokens >= need {
            b.micro_tokens -= need;
            Decision::Allow { remaining: b.micro_tokens / MICRO }
        } else {
            let missing = need - b.micro_tokens;
            Decision::Deny { retry_after_ms: missing.div_ceil(self.rate) / 1000 + 1 }
        }
    }
}

fn main() {
    let mut l = Limiter::new(10, 20); // 10 req/s, burst 20
    let mut allowed = 0;
    for _ in 0..30 {
        if matches!(l.check("k", 1, 0), Decision::Allow { .. }) { allowed += 1; }
    }
    assert_eq!(allowed, 20);
    assert_eq!(l.check("k", 1, 0), Decision::Deny { retry_after_ms: 101 });
    // 1 second later: 10 tokens refilled.
    let mut allowed = 0;
    for _ in 0..30 {
        if matches!(l.check("k", 1, 1_000_000), Decision::Allow { .. }) { allowed += 1; }
    }
    assert_eq!(allowed, 10);
    // Other keys are independent.
    assert!(matches!(l.check("other", 1, 1_000_000), Decision::Allow { remaining: 19 }));
    // Clock regression does not mint tokens.
    assert!(matches!(l.check("k", 1, 500_000), Decision::Deny { .. }));
    println!("ok");
}
```

---

## 11. Day-by-day plan (8 days, 2-3 h/day)

Files `labs.md`, `project.md`, `drills.md`, `review.md` live beside this README. Lab numbering follows the "Lab spec" subsection of each design.

| Day | Focus | Do |
|---|---|---|
| 1 | Method and design 7 (IDs) | Read sections 1 and 8; run the Rust examples 10.2; labs.md lab 15a.7; drills.md estimation drills 1-3 (bit budgets, birthday math) |
| 2 | Design 1 (shortener) | Read section 2 and 10.1; labs.md lab 15a.1; start project.md (shortener + limiter + ID generator integrated build), write its Requirements and Estimation sections |
| 3 | Design 2 (limiter) | Read section 3 and 10.4; labs.md lab 15a.2; project.md milestone: limiter in front of the shortener create endpoint |
| 4 | Design 3 (KV) | Read section 4; labs.md lab 15a.3 (simulators first, then partition test); drills.md: redraw the ring and quorum diagrams from memory |
| 5 | Design 4 (feed) | Read section 5 and 10.3; labs.md lab 15a.4; drills.md: fan-out arithmetic and tail-at-scale drills |
| 6 | Design 5 (chat) | Read section 6; labs.md lab 15a.5; drills.md: reconnect-storm sizing and watermark receipts |
| 7 | Design 6 (notifications) | Read section 7; labs.md lab 15a.6; project.md: failure injection milestone with `sdm proxy`/`sdm backend` |
| 8 | Integrate and review | Finish project.md design doc (all ten template sections plus failure analysis with measured numbers); review.md self-check; do two interview prompts under 45 minutes each and score with the rubric in section 1 |

Time budget rule: spend 40% reading/designing, 40% building and measuring, 20% writing. Do not skip the "break it" steps; they are where the failure analysis comes from.

---

## 12. Anti-patterns and interview traps

- **Boxes before numbers.** Starting with "API gateway, load balancer, cache, DB" before stating QPS and storage.
- **"Use Kafka" with no property named.** Say what you need: per-key ordering, replay, buffering, decoupling; and what it costs.
- **Sequential short codes exposed publicly**, or a hash of the URL with no secret, leaving the code space enumerable.
- **301 for analytics-bearing redirects.**
- **Treating R+W>N as strong consistency.**
- **LWW without discussing clock skew**; tombstones without repair deadlines.
- **Fan-out-on-write for everyone**, or pull for everyone; no mention of the follower distribution tail.
- **Timestamps to order chat messages.**
- **Per-message receipts rows** in group chats.
- **A single notification queue** with a priority column.
- **Claiming exactly-once delivery** to an external provider.
- **Snowflake worker id from hostname hash** or from a pod ordinal without lease/fencing.
- **UUIDv4 as the clustered primary key of a billion-row table.**
- **No failure story for the dependency you just added** (every new box is a new way to fail; state its fail mode).
- **Ignoring the retry path**: retries multiply load by up to the retry count at the worst moment.
- **Averages instead of percentiles and tail composition.**

---

## 13. Further reading

- Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapters on partitioning, replication, consistency, stream processing.
- Giuseppe DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store" (SOSP 2007).
- Avinash Lakshman and Prashant Malik, "Cassandra: A Decentralized Structured Storage System" (2010).
- Fay Chang et al., "Bigtable: A Distributed Storage System for Structured Data" (OSDI 2006).
- James C. Corbett et al., "Spanner: Google's Globally-Distributed Database" (OSDI 2012).
- Leslie Lamport, "Time, Clocks, and the Ordering of Events in a Distributed System" (1978).
- Sandeep Kulkarni et al., "Logical Physical Clocks and Consistent Snapshots in Globally Distributed Databases" (hybrid logical clocks, 2014).
- Jeffrey Dean and Luiz Andre Barroso, "The Tail at Scale" (Communications of the ACM, 2013).
- Betsy Beyer et al., *Site Reliability Engineering* (Google, O'Reilly, 2016), chapters on handling overload and cascading failures.
- Alex Petrov, *Database Internals* (O'Reilly, 2019): LSM trees, anti-entropy, consensus.
- Brendan Burns and others, and Marc Brooker's essays on retries, timeouts and backoff with jitter (Amazon Builders' Library: "Timeouts, retries, and backoff with jitter").
- P. Leach, M. Mealling, R. Salz, RFC 4122 (UUIDs) and RFC 9562 (UUID versions 6, 7, 8; 2024).
- Pat Helland, "Life beyond Distributed Transactions: an Apostate's Opinion" (CIDR 2007) for idempotency and entity-scoped consistency.
- Flickr engineering, "Ticket Servers: Distributed Unique Primary Keys on the Cheap" (2010); Instagram engineering, "Sharding & IDs at Instagram" (2012).
- Daniel Peng and Frank Dabek, "Large-scale Incremental Processing Using Distributed Transactions and Notifications" (Percolator, OSDI 2010) for timestamp oracles.
- Ben Treynor et al. / Cloudflare and Stripe engineering blogs on rate limiting ("Scaling your API with rate limiters", Stripe, 2017).
