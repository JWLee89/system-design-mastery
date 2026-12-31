# Module 16 drills: twenty timed design prompts

Each prompt is a 45-minute interview-style design exercise (README section 11.1 phases: requirements 0-5, estimation 5-10, API and data model 10-15, architecture 15-30,
deep dive 30-40, wrap-up 40-45). Use a timer, talk aloud or write on one sheet, then grade yourself against the shared rubric (below) and the prompt's checklist, and only then open the
worked answer. The worked answers are compact reference designs with the numbers recomputed twice; a good attempt will differ in details but should match on the numbers within about 3x and on the dominant constraint.

## Shared rubric (README 11.3)

Score each dimension 0-4 (0 absent; 1 named but generic; 2 correct but unquantified, one option; 3 quantified, justified, alternative rejected with a reason; 4 staff: names the dominating constraint,
shows the number that proves it, states what would change the decision, anticipates the follow-up). Weighted score `= sum(score x weight) / 4`: below 50 not ready; 50-69 senior-capable with gaps; 70-84 strong;
85+ staff-level.

| Dimension | Weight |
|---|---|
| Requirements | 10 |
| Estimation | 15 |
| Data model | 15 |
| Architecture | 20 |
| Trade-offs | 15 |
| Failure handling | 15 |
| Communication | 10 |

Each prompt below adds a checklist (**Must hit**) used to set the Architecture, Trade-offs and Failure scores, and **Fatal flaws** that cap the score at 2 on the affected dimension. Record dimension scores in
`PROGRESS.md`; a trend over 20 prompts means more than one score. Repeat any prompt scoring under 60 after one week.

---

## Prompt 1: Rate limiter as a shared service

1M clients, 500k checks/s peak, accuracy within 5%, must fail open.
**Must hit:** token bucket versus sliding window counter; atomic Redis Lua; local pre-aggregation or leases for heavy keys with the error bound; fail-open policy and fallback; clock source; retries charged.
**Fatal flaws:** read-modify-write over two round trips; no failure policy.

<details><summary>Answer</summary>

* Estimate: 500k/s; state per key about 150 B x 1M active keys = 150 MB (memory is trivial; ops/s is the constraint). A Lua check-and-decrement sustains about 60k/s per Redis shard; at 50% target utilization a shard carries 30k/s, so `500k / 30k = 16.7`, 17 shards; local pre-aggregation of heavy keys cuts central ops 5-20x.
* Algorithm: token bucket (rate R, burst B) via GCRA or two fields; Lua script refills from `TIME`, compares to cost, decrements, sets TTL `B/R`. Sliding-window counter for coarse per-minute quotas (prev x (1 - elapsed/window) + curr).
* Distributed accuracy: leases of `k` tokens per node bound over-admission by `nodes x k`; use for keys above about 5,000/s only; light keys check centrally (p99 added about 0.5 ms in-AZ).
* Failure: timeout 5 ms then fail open per rule (login attempts fail closed); local fallback limiter at `rate/nodes`; rule versions pushed with skew alert.
* Trade-offs: central strongly consistent counter rejected (500k writes/s); gossip counters over-admit by `nodes x rate x gossip_interval`; gateway-local only is simple but inaccurate with skewed LBs.
* Variations: 200k/s on one key (sub-buckets or leases); multi-region budgets rebalanced every few seconds.
</details>

---

## Prompt 2: URL shortener with click analytics

100M new URLs per month, 10:1 to 100:1 read ratio, 10 ms redirect p99.
**Must hit:** estimation; ID generation options with collision argument; cache sizing; analytics off the hot path; hot keys; custom aliases; 301 versus 302.
**Fatal flaws:** synchronous analytics write; enumerable sequential codes.

<details><summary>Answer</summary>

* Estimate: `100M / 2.592M s = 38.6 creates/s` average, 116/s peak. Reads: 10:1 gives 386/s average, 100:1 gives 3,858/s average, about 11.6k/s peak. Storage `100M x 300 B = 30 GB/month`, 1.8 TB over 5 years. Code space `62^7 = 3.5 x 10^12`; 5 years is 6B codes: 0.17% occupancy (collisions about 0.17% of creates).
* Design: stateless redirect service, Redis cache (about 5% of codes hold over 90% of hits on a Zipf workload), KV or sharded SQL for mappings (hash by code), CDN or edge for 10 ms. Codes by counter blocks plus a keyed bijection, or hash with conditional insert.
* 302 not 301 (analytics and revocation); click events on a bounded in-process queue to Kafka keyed by code; ClickHouse rollups; HLL uniques.
* Hot key: L1 in-process cache TTL 1-5 s, single-flight; 404 negative cache 30 s.
* Failure: cache loss multiplies DB reads by `1/miss_ratio`; admission control; Kafka outage must not fail redirects.
* Aliases: strongly consistent unique insert per alias; reserve generated codes' format.
</details>

---

## Prompt 3: News feed

300M users, celebrities with 50M followers.
**Must hit:** push versus pull versus hybrid with numbers; celebrity burst; timeline store bounds; cold start; ranking hook; cursor pagination.
**Fatal flaws:** push for everyone; offset pagination.

<details><summary>Answer</summary>

* Estimate (assume 100M DAU x 10 loads): `1B/day = 11.6k reads/s`, 35k/s peak. Posts 20M/day = 231/s. Average 200 followers: push inserts `20M x 200 = 4B/day = 46k/s` average, 139k/s peak. Celebrity post: 50M inserts; at 100k/s that is `500 s`, and it blocks others in a shared queue.
* Hybrid: push for authors below a threshold (10k-100k followers, picked so one post's fan-out fits the worker pool within the 5 s visibility SLO); pull and merge celebrity lists at read time (bounded count). Timeline cache of 800 IDs per active user: `800 x 8 B = 6.4 KB x 100M = 640 GB` raw, about 1.5-2 TB with overhead.
* Pagination by post-id cursor (time-ordered ids); deletes filtered at read time; edits hydrated at read.
* Failure: fan-out lag (priority lanes, shed inactive followers); cache loss herd (rate-limited rebuild, degraded smaller feed); pure pull tail: K = 200 lookups at p99 5 ms gives `1 - 0.99^200 = 86.6%` reads with a tail hit.
* Backfill for new follows: pull last N posts of the new followee at follow time.
</details>

---

## Prompt 4: Chat for 50M DAU with groups up to 10k

**Must hit:** connection gateways and capacity math; per-room ordering with a single writer; offline inbox and cursor; presence cost; large-room path; reconnect storms.
**Fatal flaws:** timestamp ordering; per-message receipt rows in groups; no fencing for the room owner.

<details><summary>Answer</summary>

* Estimate: 30% concurrent = 15M connections; 250k per gateway gives 60 gateways (plan 90 for N+2 and reconnect surges). Messages 40/user/day: `2B/day = 23k/s`, 69k/s peak. Heartbeats `15M/30 s = 500k/s`, batched per gateway.
* Design: gateway holds sockets and a session registry (user to gateway, TTL); message service owns each conversation (lease plus fencing epoch), assigns `seq`, persists keyed `(conv, seq)`, acks, routes to online gateways, else push. Receipts as `delivered_upto/read_upto` watermarks.
* Large rooms (10k): one message is 10k deliveries; a room at 10 msg/s is 100k deliveries/s. Use per-room workers, batch delivery per gateway (one message to a gateway with a member list), no per-member presence, pull-on-read for inactive members, receipts disabled or sampled above 100 members.
* Failure: gateway death triggers 250k reconnects: jittered backoff spreads them to `250k/30 = 8.3k/s`; duplicate owner fixed by epoch fence; storage node loss by quorum writes before ack.
</details>

---

## Prompt 5: Notification system

1B per day across push, email and SMS.
**Must hit:** priority queues and isolation; dedup with idempotency keys; retries with jitter and breakers; per-provider limits; preferences and quiet hours; campaign pacing.
**Fatal flaws:** one FIFO; claiming exactly-once delivery.

<details><summary>Answer</summary>

* Estimate: `1B/86,400 = 11.6k/s` average; campaign of 50M in 10 min is `83k/s`. SMS at 100/s per sender number: 50M takes 5.8 days on one number, 139 numbers for one hour. Dedup store 1B keys x 80 B = 80 GB with 24 h TTL.
* Design: intake with `Idempotency-Key` (atomic set-if-absent), preference and cap check, topics per channel and per priority (critical, transactional, bulk), worker pools with reserved capacity, provider adapters with breakers and failover, DLQ, status events to analytics.
* Isolation arithmetic: a 50M bulk backlog at 20k/s takes 2,500 s; an OTP behind it in one queue waits 41.7 min.
* Failure: provider hang (breaker opens, failover provider, queue age bounded); worker crash after provider accept (at-least-once; use provider idempotency key if offered); invariant accepted = delivered + dead-lettered + suppressed.
* Quiet hours: deferral queue by time zone; frequency caps by atomic counters.
</details>

---

## Prompt 6: Ride dispatch

1M drivers, location every 4 s.
**Must hit:** write rate; geo index choice; matching latency; hot cities; CAS on driver state; location as soft state.
**Fatal flaws:** persisting every update in the primary DB; a single geohash cell search.

<details><summary>Answer</summary>

* Estimate: `1M/4 = 250k updates/s`, 60 B each = 15 MB/s; index `1M x 100 B = 100 MB` (tiny). Trips: 10M/day = 116/s, 350/s peak; 80 GB/day mostly breadcrumbs.
* Design: regional in-memory grid (geohash precision 6, about 24 drivers per cell at 33/km^2), ring expansion with a stopping bound; sharded by city for blast radius and CPU; breadcrumbs batched to append-only storage; trip state in a durable store.
* Dispatch: query top 5, `UPDATE drivers SET state='OFFERED' WHERE id=? AND state='FREE'`, offer with TTL, accept CAS; escalate radius on timeout.
* Failure: index loss recovers in about two update intervals; stale locations filtered by `ts`; surge as a smoothed feedback loop with quote lock; hot downtown cells use finer precision or quadtree.
</details>

---

## Prompt 7: Payment ledger

Double-entry, no money lost, audits.
**Must hit:** immutable entries; idempotency; invariants; isolation level; hot account; reconciliation; sharding by account and cross-account transfers.
**Fatal flaws:** floats; updating balances without ledger lines; no idempotency key.

<details><summary>Answer</summary>

* Estimate (assume 10M transfers/day): 116/s average, 347/s peak; two lines each (plus fees): 695 lines/s peak. A hot account updated by every transfer with a 2 ms row lock holds 500/s: sub-accounts or append-only lines with periodic balance rollup.
* Model: accounts, transactions, lines (`txn_id, line_no, account, amount_minor, currency`); amounts are integers in minor units; transaction lines sum to zero per currency (check with a continuous invariant query).
* Idempotency table keyed by `(client, key)` with request hash; transaction insert and idempotency completion in one DB transaction.
* Isolation: serializable or `SELECT FOR UPDATE` on the two accounts in a consistent order (avoid deadlocks), or use append-only lines and compute balances by sum with a checkpointed balance.
* Cross-shard transfers: saga with an intermediate in-flight account and compensations, or keep both accounts on one shard by design; avoid 2PC.
* Reconciliation: three-way join (ledger, PSP, bank), classified exceptions; backup restore test. Audit: append-only with hash chaining optional.
</details>

---

## Prompt 8: File sync (Dropbox-like)

500M users, 10 PB.
**Must hit:** chunking and content-addressed dedupe; metadata versus blob split; sync protocol and conflict resolution; resumable upload; garbage collection.
**Fatal flaws:** storing blobs in the metadata DB; whole-file re-upload on any change.

<details><summary>Answer</summary>

* Estimate: 10 PB / 500M = 20 MB average per user (heavy tail). Chunks of 4 MB average (content-defined boundaries): `10 PB / 4 MB = 2.5B` chunks; chunk index about 48 B each = 120 GB; file metadata (paths, versions) sharded by user id.
* Design: client computes chunk hashes, asks which are missing, uploads missing chunks via presigned multipart directly to object storage; commits a file version as a manifest of chunk hashes (atomic metadata transaction); other devices get change notifications and fetch manifests, then missing chunks.
* Dedupe: cross-user dedupe saves storage but leaks existence (probing); scope to per-user or encrypt convergently with caveats. Garbage collection by reference counts or mark-and-sweep with a grace period.
* Conflicts: server orders versions per file; a concurrent edit produces a "conflicted copy" file rather than silent loss. Notification channel with long poll; cursor-based sync.
* Failure: partial upload resumes by chunk; metadata loss recovered from chunk store plus logs; quota enforcement.
</details>

---

## Prompt 9: Video upload and streaming

500 hours uploaded per minute.
**Must hit:** resumable direct-to-storage upload; transcoding pipeline with chunk parallelism and Amdahl; ABR ladder; CDN fill cost and tiering; storage tiers; poison jobs.
**Fatal flaws:** uploads through app servers; one giant transcode per video.

<details><summary>Answer</summary>

* Estimate: 500 h/min is `30,000 video-min/min`, `43.2M video-min/day`; at about 18.75 MB per source minute that is `810 TB/day` ingress (9.4 GB/s). Transcoding at 4 core-min per video-min: `43.2M x 4 / 1,440 = 120,000` cores on average; the queue absorbs peaks. Delivery bandwidth dominates the bill.
* Design: presigned multipart upload, complete event, validation, split into keyframe-aligned chunks, parallel chunk tasks via a queue (idempotent, deterministic outputs), merge and manifest (HLS/DASH), publish; first playable low rendition in a fast lane.
* Speedup limit: with 7% serial fraction the asymptote is 13.8x; shrink split and merge.
* CDN: tiered cache with origin shield; immutable segments, mutable short-TTL manifests; hit ratio concave in capacity (Zipf); cold content tiered to cheaper storage.
* Failure: poison chunk goes to DLQ after 3 attempts and the video fails visibly; worker loss reruns the chunk; checksums match fault-free runs.
</details>

---

## Prompt 10: Distributed job scheduler

10M scheduled jobs, at-least-once with minimal duplicates.
**Must hit:** time-bucketed or indexed due scan; `SKIP LOCKED` or partitioned ownership; leases and fencing; idempotency; cron clustering; misfire policy; poison jobs.
**Fatal flaws:** exactly-once claim; local clocks as authority.

<details><summary>Answer</summary>

* Estimate: 10M jobs at 1 run/hour is `2.8k/s` average; cron clustering (10% in the 60 s after each hour) gives `1M/60 = 17k/s`; design for 20k/s. Claim batches of 500 rows: 40 batches/s, a few dispatchers.
* Design: `jobs(next_fire_at indexed)`; dispatchers claim due rows with `FOR UPDATE SKIP LOCKED`, set `lease_until` and increment a fencing token, enqueue to workers; workers heartbeat; completion requires the current token; unique `(job_id, scheduled_for)` per run.
* Time: database time only; dispatcher clocks skew.
* Failure: dispatcher crash (lease expiry reclaims); paused worker (stale token gets 409); poison job (max attempts then DLQ); outage misfire policy (`fire_once`, `skip`, `fire_all`).
* Trade-offs: Redis sorted set (fast but weaker durability), time-wheel in memory (needs persistence and sharding), Kafka delay topics (coarse). Idempotent effects are the real exactly-once.
</details>

---

## Prompt 11: Typeahead

10k qps peak, p99 50 ms, updated hourly.
**Must hit:** trie versus prefix index; top-k precompute; caching by prefix; offline aggregation; personalization boundary; blocklist.
**Fatal flaws:** database query per keystroke.

<details><summary>Answer</summary>

* Estimate: 100M distinct queries x 25 B = 2.5 GB strings, 10-20 GB with structure: fits in memory on every replica; 10k qps is trivial per node (in-process lookup microseconds), so replicas are for availability and p99.
* Design: logs to hourly aggregation (counts with recency weights) to build an immutable top-10 per prefix trie or sorted array with range-max; validated and atomically hot-swapped. CDN and browser cache for prefixes up to length 3 (Zipf head); client debounce 100-300 ms.
* Blocklist: runtime overlay applied at query time within a minute. Personalization: blend a small per-user recent-queries list client-side or server-side outside the main index.
* Failure: bad index (validate by sampling against brute force), swap rollback, cold start (load index from object store).
</details>

---

## Prompt 12: Distributed cache service

1M ops/s, 10 TB.
**Must hit:** consistent hashing with vnodes; replication; hot keys; eviction; rebalancing cost; client versus proxy routing; stampede and stale-set race.
**Fatal flaws:** mod-N sharding; no plan for node loss.

<details><summary>Answer</summary>

* Estimate: assume the working set for a 95% hit ratio is 20% of 10 TB = 2 TB; `2 TB / 64 GB = 31.25`, 32 nodes (48 with replicas and headroom); `1M/32 = 31k ops/s` per node. Origin load: 5% misses = 50k reads/s.
* Design: client-side or proxy routing by consistent hash (128 vnodes per node, about 9% imbalance), replicas for hot keys, LRU/2Q/ARC chosen from a hit-ratio curve on your trace.
* Node loss: 1/32 = 3.1% keys cold; origin reads rise by about 30k/s (the node's hit traffic misses); mitigate with request collapsing, gutter pool, admission control.
* Add a node: moves 1/33 = 3% of keys (`mod` would move 97%). Hot keys: detect and replicate or L1; stale-set race fixed with leases or versioned sets.
</details>

---

## Prompt 13: Ticketing with a flash sale

50k seats, 1M users arrive at once.
**Must hit:** waiting room; holds with TTL; DB predicate as safety; cache seat map; fairness and bots; payment ordering.
**Fatal flaws:** oversell possible; DB hit by every seat-map request.

<details><summary>Answer</summary>

* Estimate: 1M users x 5 refreshes/60 s is 83k req/s (167k at 2M users); reservations at most 50k over 30 s, 1.7k/s. So over 95% of requests must not reach the DB. Row-lock ceiling `1/hold_time`: 3 ms gives 333/s per row (150 s to sell 50k), 0.3 ms gives 3,333/s (15 s), 16 buckets give about 50k/s.
* Design: waiting room admits 2,000/s (1M users drain in `1M/2,000 = 500 s`, 8.3 min) with signed tokens; seat map from cache with 1-2 s staleness; hold via conditional update; per-user limit; sold-out flag in memory; confirm with payment (authorize, confirm, capture); reaper returns expired holds.
* Safety is the DB predicate `WHERE available >= 1` (plus CHECK); queue and gate are load control only.
* Fairness: randomized admission within an arrival window, per-account and per-device limits, proof-of-work or verified accounts for bots.
</details>

---

## Prompt 14: Metrics and alerting platform

10M series, 1M samples/s.
**Must hit:** TSDB layout and compression; cardinality limits; downsampling; alert path isolation; multi-tenancy; percentiles.
**Fatal flaws:** unbounded labels; averaging percentiles.

<details><summary>Answer</summary>

* Estimate: 1M samples/s x 16 B = 16 MB/s raw (1.4 TB/day); at 1.5 B compressed 1.5 MB/s = `130 GB/day`; 15 days = 1.94 TB, x3 replicas = 5.8 TB. Head memory `10M x 3 KB = 30 GB`.
* Design: agents buffer and push; ingesters keep a 2-hour head with WAL and cut immutable blocks to object storage; distributors hash series to ingesters with replication 3; compaction and downsampling (5 min, 1 h) store min, max, sum, count (histograms for percentiles).
* Cardinality: per-tenant series limits that reject new series with 429 while existing ones continue.
* Alerts: evaluated by a separate path on recent data with its own resources; dead-man's switch; query limits protect against heavy dashboards.
</details>

---

## Prompt 15: Web crawler

1B pages per month, politeness.
**Must hit:** frontier with priority and per-host queues; dedupe (URL normalization, content hash); DNS; robots.txt; trap detection; recrawl.
**Fatal flaws:** ignoring politeness; unbounded depth.

<details><summary>Answer</summary>

* Estimate: `1B / 2.592M s = 386 pages/s`, 100 KB each = 38.6 MB/s (309 Mbit/s). At 1 request/s per host, at least 386 hosts in rotation. Outlinks 50 per page: `19.3k` dedupe lookups/s. Bloom filter for 10B seen URLs at 1%: `10e9 x 9.585 bits = 12 GB`.
* Design: frontier = priority queues front-ending per-host back queues with `next_allowed_at`; fetchers lease hosts; DNS cache; robots cached per host; parse, normalize URLs, dedupe (Bloom plus exact check on store), content hash and SimHash for near-duplicates; store raw to object storage; recrawl by change-rate estimate.
* Traps: depth and URL-pattern limits, per-host page caps. Failure: crawler restart from persisted frontier refetching under 1% of pages.
</details>

---

## Prompt 16: Collaborative document editing

100 editors per doc, 10M docs.
**Must hit:** OT versus CRDT; single sequencer per document; snapshots plus log; presence; offline merge; hot-document ceiling.
**Fatal flaws:** last-write-wins on whole documents.

<details><summary>Answer</summary>

* Estimate: 10M docs x 50 KB = 500 GB text. Hot doc: 100 editors x 2 ops/s = 200 ops/s in, outbound each op to 99 others = 19.8k messages/s (batch every 50-100 ms). Fleet: 1M sessions x 25% typing x 2/s = 500k ops/s inbound.
* Design: per-document session owner (lease plus epoch) orders ops (revision numbers), transforms against concurrent ops (TP1 suffices with a central order), appends to a log, acks, broadcasts; snapshots every N ops; clients dedupe by `(client, seq)`. CRDTs (sequence CRDT) when peer-to-peer or heavy offline use, at the cost of per-character metadata and tombstones.
* Test with randomized multi-client fuzzing for convergence; failure: owner failover by epoch CAS; replay equals live state.
</details>

---

## Prompt 17: Multi-tenant SaaS API platform

10k tenants, one has 100x the traffic.
**Must hit:** per-tenant quotas; isolation tiers; noisy neighbor; shuffle sharding; metering; backpressure.
**Fatal flaws:** shared pool without limits; billing from sampled logs.

<details><summary>Answer</summary>

* Quotas: token bucket per tenant and per endpoint class; weighted fair queuing for shared pools; concurrency limits per tenant (a slow tenant cannot hold all workers: `concurrency = rate x latency`).
* Isolation tiers: free and standard tenants share cells; large tenants get dedicated cells or reserved capacity.
* Shuffle sharding: 100 workers, each tenant mapped to 5 workers: `C(100,5) = 75,287,520` combinations; a poisoned tenant affects another tenant fully with probability `1/75M = 1.3e-8`, and shares at least one worker with 23% of tenants (each of whom still has 4 healthy workers).
* Metering: count at the edge into an append-only log with idempotent aggregation; reconcile with downstream usage; keep a late-event policy. Cell architecture bounds blast radius.
</details>

---

## Prompt 18: Feature flag service

10k servers evaluating 1M flags.
**Must hit:** push versus poll; local evaluation with cached rules; consistency window; fail-safe defaults; audit; targeting rules.
**Fatal flaws:** remote call per evaluation; no default on outage.

<details><summary>Answer</summary>

* Estimate: all rules for 1M flags at 200 B = 200 MB, too big to ship everywhere: segment by service and environment (about 1,000 flags per service = 200 KB per server). Polling every 30 s with ETag: `10k/30 = 333 req/s` (mostly 304); or streaming (SSE) with 10k connections for updates in seconds.
* Design: control plane stores rules with versions and audit; a CDN or relay tier distributes snapshots; SDKs evaluate locally with in-memory rules, deterministic hashing of user id for percentage rollouts (stable buckets).
* Consistency window equals the poll interval or stream delay; document it. Failure: relay down means last-known-good rules; cold start uses baked-in defaults; kill switches go through the fast path.
</details>

---

## Prompt 19: Real-time leaderboard

100M players, top-k and own rank.
**Must hit:** sorted sets; sharded top-k merge; approximate rank for the tail; write amplification; windows (daily, weekly); ties.
**Fatal flaws:** SQL `ORDER BY` on each request; ignoring ties.

<details><summary>Answer</summary>

* Estimate: a Redis sorted set holds about 64-100 B per entry: 100M x 100 B = 10 GB, feasible on one big node; writes at 5 games per player per day are `500M/day = 5.8k/s`; rank lookup is O(log N) = about 27 steps.
* Design: one ZSET per leaderboard and window; top-k by `ZREVRANGE`; own rank by `ZREVRANK`; if sharded by score range or hash, top-k merges k from each shard, own rank approximated for the tail using score histograms (exact for the top 10k).
* Windows: key per day or week with TTL; rollups at window close. Ties broken by earliest achievement (score encoding with timestamp).
* Failure: replica failover loses the last writes (acceptable with a rebuild from the event log); hot leaderboard cached for top-100 with 1-2 s TTL.
</details>

---

## Prompt 20: Migrate a 20 TB monolithic Postgres to a sharded fleet with zero downtime

**Must hit:** shard key with skew analysis; logical shards much more than nodes; CDC or dual-write with verification; backfill math; cross-shard queries; cutover and rollback; ID generation.
**Fatal flaws:** big-bang cutover; no rollback.

<details><summary>Answer</summary>

* Backfill math: 8 parallel streams at 100 MB/s is 800 MB/s: `20 TB / 0.8 GB/s = 25,000 s = 6.9 h` in theory; throttled to 20% of capacity to protect production, `34.7 h`. Verify with per-range counts and checksums.
* Design: choose a shard key with high cardinality and even distribution (tenant or user id), 1,024 logical shards on 8-16 nodes so rebalancing moves whole logical shards; a routing layer (directory) maps key to shard; time-ordered distributed IDs (Snowflake) for new rows.
* Phases: (1) expand: create shards, schema; (2) CDC from the monolith into shards (snapshot LSN then stream); (3) verify continuously (counts, checksums, shadow reads); (4) cut reads by percentage; (5) cut writes per shard with a short write pause or dual write with the old as source of truth; (6) keep CDC reverse for rollback; (7) contract: retire the monolith after a bake period.
* Cross-shard queries: scatter-gather for rare ones, an OLAP copy for reports. Failure: lag alerts, WAL retention caps on the slot, rollback triggers on mismatch rate.
</details>
