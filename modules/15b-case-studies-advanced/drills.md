# Module 15b drills: estimation and reasoning for the advanced designs

Fifteen drills. Attempt with a timer (8-12 minutes each), write assumptions first, then open the answer. Every number was computed
twice. Peak factor is 3x unless stated; a day is 86,400 s.

---

## Drill 1: Ledger sizing and the hot account

50M payments/day; each posts 4 ledger lines of 100 B; indexes double the storage. Peak is 3x the average. (a) Lines per day, storage per day and per year. (b) Peak line
inserts per second. (c) Every payment also updates the platform fee account row inside its transaction, holding the row lock for 2 ms. What is the throughput ceiling
for that one row, and how many sub-accounts are needed at peak with the row at 50% utilization?

<details><summary>Answer</summary>

(a) `50M x 4 = 200M` lines/day; `200M x 100 B x 2 = 40 GB/day`; `x 365 = 14.6 TB/year`.
(b) Average payments `579/s`, peak `1,736/s` (the lesson rounds to 1.7k); lines `1,736 x 4 = 6,944/s`, about 6.9k. One Postgres primary can absorb this when the rows are
independent.
(c) Lock hold 2 ms gives `1/0.002 = 500` updates/s on one row regardless of hardware. Peak demand 1,736/s exceeds it 3.5x. At 50% utilization each sub-account carries 250/s, so
`1,736/250 = 6.9`, so 8 sub-accounts (use 16 for headroom), summed at read time. Alternative: append-only ledger lines with a periodic balance rollup, so no row is hot.
</details>

---

## Drill 2: Idempotency table sizing

50M payment requests/day; keys retained 7 days; each row stores key (36 B), request hash (32 B) and the stored response (about 200 B), call it 300 B with overhead. Size it, and say what the
retention window means for client behavior.

<details><summary>Answer</summary>

`50M x 7 x 300 B = 105 GB`. Fits on one node; partition by day so expiry is a partition drop. The window is a contract: a retry after 7 days with the same key creates a second payment, so clients
must not retry beyond it, and the API documents the window. The same key with a different body must return 422, which is why the request hash is stored.
</details>

---

## Drill 3: Reconciliation exceptions budget

SLO: exceptions under 0.01% of payments after T+3. (a) How many exceptions per day at 50M payments/day are allowed? (b) If each costs 5 minutes of analyst time, how many analysts per day
(8 working hours)? (c) What does that imply for automation?

<details><summary>Answer</summary>

(a) `50M x 0.0001 = 5,000` per day. (b) `5,000 x 5 min = 25,000 min = 416.7 h`, about 52 analysts at 8 h/day. (c) The budget is too loose to staff manually; automate classification
(missing versus extra versus amount mismatch) and auto-resolve the common causes (late settlement, known fee differences) so humans see a small tail, and tighten the SLO or invest in root-cause
fixes for the top classes.
</details>

---

## Drill 4: Ride-hailing update stream and cell size

1M drivers online, one location update per 4 s, 60 B each. (a) Updates per second and bandwidth. (b) Geo index size at 100 B per driver. (c) A city has 20,000 drivers over 600
km^2; with geohash precision 6 cells of about 1.2 km x 0.61 km (0.73 km^2), how many drivers per cell on average, and is that cell size reasonable? (d) Trip storage: 10M trips/day, 1 KB row plus 300
breadcrumbs of 24 B.

<details><summary>Answer</summary>

(a) `1M / 4 = 250,000/s`; `250,000 x 60 B = 15 MB/s`. (b) `1M x 100 B = 100 MB`: tiny, so shard by city for blast radius, locality and CPU (250k updates/s is the load), not memory.
(c) Density `20,000 / 600 = 33.3 drivers/km^2`; per cell `33.3 x 0.73 = 24.3`: right in the "few dozen" sweet spot for ring-expansion with k=5. Downtown density can be 10-50x higher, so use a
finer precision there or adaptive cells (quadtree).
(d) Breadcrumbs `300 x 24 B = 7.2 KB`; per trip `8.2 KB`; `10M x 8.2 KB = 82 GB/day`, mostly breadcrumbs, written to cheap append-only storage.
</details>

---

## Drill 5: Video ingest and compute

500k uploads/day at 150 MB. (a) Ingress average and peak. (b) Compute: 4M video-minutes/day at 4 core-minutes per video-minute: average cores. (c) Delivery: 200M views/day, 6 minutes at 2.5 Mbps.
Egress per day and average bandwidth. (d) With the queue absorbing peaks over 24 hours, what do you size compute for?

<details><summary>Answer</summary>

(a) `500k x 150 MB = 75 TB/day`; `75e12 / 86,400 = 0.868 GB/s` average; peak 3x `2.6 GB/s = 20.8 Gbit/s`.
(b) `4M x 4 = 16M core-min/day`; `16M / 1,440 = 11,111` cores average (about 11k).
(c) Per view `6 x 60 s x 2.5 Mbps = 900 Mbit = 112.5 MB`; `200M x 112.5 MB = 22.5 PB/day`; `22.5e15 / 86,400 = 260 GB/s = 2.08 Tbit/s` average. That is why the CDN and origin shield dominate the design.
(d) If latency targets allow deferring most work (except the first playable rendition, target under 3 min), size for the average (11k cores) plus the fast-lane capacity for the interactive
rendition; the queue converts peak into delay. If every video needed the full ladder within 3 minutes you would size for the peak (about 33k cores).
</details>

---

## Drill 6: Parallel speedup (Amdahl)

A transcode job: serial split 0.3 s, 32 chunk tasks of 0.2 s each, serial merge 0.2 s. (a) Time and speedup for W = 4, 8, 16, 32 workers (cores unconstrained). (b) Asymptotic speedup. (c) With 16
cores and W = 32 workers what changes?

<details><summary>Answer</summary>

Serial `0.5 s`, parallel `6.4 s`, total `6.9 s` at W=1. `T(W) = 0.5 + 6.4/W`: W=4: `2.1 s`, speedup `3.29`; W=8: `1.3 s`, `5.31`; W=16: `0.9 s`, `7.67`; W=32: `0.7 s`, `9.86`.
(b) `6.9 / 0.5 = 13.8x`. (c) With 16 cores, more than 16 busy workers do not run in parallel, so `T = 0.5 + 6.4/16 = 0.9 s`, speedup 7.67; 32 workers add scheduling overhead, no benefit. Shrink the serial part (parallelize
split via keyframe-aligned offsets, make merge a manifest write) before adding workers.
</details>

---

## Drill 7: Scheduler capacity

10M jobs, 10% fire in the 60 s after each hour (cron clustering). Each claim batch takes 500 due rows with `SKIP LOCKED` in about 20 ms. (a) Peak fires per second. (b) Claim batches per second needed.
(c) Dispatchers needed if one dispatcher completes 40 batches/s with 2x headroom. (d) Lease length and heartbeat for jobs with p99 runtime 20 s.

<details><summary>Answer</summary>

(a) `1M / 60 = 16,667/s` (the lesson rounds to 17k; design for 20k). (b) `20,000 / 500 = 40` batches/s at design rate; 33.3/s at 16.7k. (c) One dispatcher does `1 / 0.02 s = 50` sequential batches/s
nominally; with a 40/s budget it covers 20k fires/s exactly; with 2x headroom use 2-4 dispatchers (they claim disjoint rows via `SKIP LOCKED`; the limit is the database write rate:
each claim also updates the row, so 20k row updates/s plus completions).
(d) Lease `>= 2-3x` the heartbeat interval and long enough that a healthy job never loses it: choose a 30-60 s lease with 10-15 s heartbeats (lease/3); jobs running 20 s heartbeat to extend. The lease length is
also the worst-case delay before a crashed worker's job is reclaimed.
</details>

---

## Drill 8: Autocomplete and crawler numbers

(a) 500M searches/day, 4 prefix requests per search: average and peak requests per second. (b) 100M distinct queries at 25 B: raw string size. (c) Crawler 1B pages/day at 100 KB: pages per
second, bandwidth. (d) At most 1 request per second per host: minimum hosts in rotation. (e) 50 outlinks per page: dedup lookups per second; Bloom filter for 100B seen URLs at 1%.

<details><summary>Answer</summary>

(a) `2B / 86,400 = 23,148/s` average; peak `69,444/s` (70k). (b) `100M x 25 B = 2.5 GB` raw (10-20 GB with the index: fits in RAM per replica).
(c) `1e9 / 86,400 = 11,574` pages/s; `11,574 x 100 KB = 1.157 GB/s = 9.26 Gbit/s`. (d) 11,574 hosts at a minimum: a frontier dominated by a few big hosts cannot reach the rate however many fetchers exist.
(e) `50B / 86,400 = 578,704` lookups/s. Bloom at 1% is 9.585 bits per URL: `100e9 x 9.585 = 958.5 Gbit = 119.8 GB`, `k = 7`; a 1% false-positive rate means about 1% of never-seen URLs are skipped.
</details>

---

## Drill 9: Collaborative editing traffic

1M open sessions at peak, 25% typing, 2 messages/s each, 100 B per op, average 2 peers per document. (a) Inbound and outbound ops/s and MB/s. (b) Raw op log per day; with 30-day retention. (c) A
hot document has 100 editors each sending 2 ops/s: inbound, outbound. What is the limit per document?

<details><summary>Answer</summary>

(a) Inbound `1M x 0.25 x 2 = 500,000/s`; outbound `500,000 x 2 = 1,000,000/s`; inbound `50 MB/s`, outbound `100 MB/s`. (b) `50 MB/s x 86,400 = 4.32 TB/day`; 30 days `130 TB` (snapshots compact this; history needs it).
(c) Inbound `200 ops/s`; outbound each op to 99 others: `19,800 messages/s` from one document. A single core of transform work handles thousands of ops/s, so the limit
is the fan-out and per-document serialization, not the transform. Batch outgoing messages (every 50-100 ms) to cut fan-out overhead.
</details>

---

## Drill 10: Metrics storage and cardinality

10M samples/s, 16 B raw, 1.5 B compressed; 100M active series; retention 15 days raw; replication 3. (a) Raw per day. (b) Compressed per day, 15 days, replicated. (c) Head memory at 3 KB per series.
(d) A new label with 100 values appears on every series: series and head memory.

<details><summary>Answer</summary>

(a) `10M x 16 B = 160 MB/s = 13.8 TB/day`. (b) `10M x 1.5 B = 15 MB/s = 1.30 TB/day`; 15 days `19.4 TB`; `x3 = 58 TB`. (c) `100M x 3 KB = 300 GB` of head memory across the ingesters.
(d) `100M x 100 = 10B` series; head memory `30 TB` (not survivable); if only a few combinations ever occur it costs only those, so the rule is bounded cardinality enforced at ingest with limits that reject with 429 while
existing series continue.
</details>

---

## Drill 11: Cache tiers and node loss

(a) Working set 2 TB, 64 GB per node: node count; 2M ops/s. (b) Hit ratio 95%: database reads per second. (c) One of 32 nodes dies: fraction of keyspace cold; peak DB reads if all of that
node's hit traffic initially misses. (d) CDN tiers: edge hit 85%, regional 70% of what reaches it, shield 60% of what reaches it: origin fraction.

<details><summary>Answer</summary>

(a) `2 TB / 64 GB = 31.25`, so 32 nodes (48 with replicas and headroom); 2M ops/s over 48 is 42k/s per node. (b) `5% x 2M = 100,000` reads/s.
(c) `1/32 = 3.125%` of keys; that node served `62,500` ops/s of which 95% were hits that now miss: `+59,375`, total about `159,000` reads/s (lesson: about 160k), a 59% jump.
Mitigate with consistent hashing (only that slice moves), request collapsing, admission control, and warming. (d) `0.15 x 0.30 x 0.40 = 0.018`: 1.8% reaches the origin; tiers multiply misses, so adding a
shield tier from 0.045 to 0.018 cuts origin load 2.5x.
</details>

---

## Drill 12: Remap fractions

(a) 32 nodes to 33 with `mod N`: fraction moved. (b) Consistent hashing, same change. (c) 8 nodes to 7 (one removed), consistent. (d) Why is jump hash unsuitable for arbitrary node removal?

<details><summary>Answer</summary>

(a) A key stays only when `h mod 32 == h mod 33`, which holds for `32` of the `1,056` residues (the lcm period of 32 and 33), so `1/33` stays: moved `32/33 = 97.0%`.
(b) Ideal: `1/33 = 3.0%` (plus ring variance). (c) The removed node's share: `1/8 = 12.5%` of keys move (to its neighbors), not more. (d) Jump consistent hash assigns keys to buckets `0..N-1`; changing `N` by one moves
about `1/N` keys, but only the last bucket can be added or removed; removing node `i` from the middle needs a mapping layer or replaces it by the last node.
</details>

---

## Drill 13: Flash-sale contention

50,000 seats go on sale; 2M users, each refreshing the seat map 5 times in 60 s. (a) Seat-map requests per second and the share that must avoid the database if you allow 8k DB reads/s. (b) Row lock hold times of 3 ms
(interactive transaction) and 0.3 ms (single conditional update): per-row ceilings and time to sell 50,000 units on one row. (c) 16 buckets with 0.3 ms hold. (d) Waiting room at 2,000 admits/s for 2M
users: time for the last user to be admitted.

<details><summary>Answer</summary>

(a) `2M x 5 / 60 = 166,667` req/s average (about 300k/s at peak). To keep DB reads under 8k/s, `1 - 8k/166.7k = 95.2%` of requests must be answered from cache or a static snapshot.
(b) `1/0.003 = 333` per second: `50,000 / 333 = 150 s` (2.5 minutes). `1/0.0003 = 3,333` per second: `50,000 / 3,333 = 15 s`.
(c) 16 buckets: about `16 x 3,333 = 53,000`/s theoretical, `50,000/53,000 = 0.94 s` (bounded then by CPU, network and the cost of discovering a bucket is empty; the sold-out scan costs up to 16 probes).
(d) `2M / 2,000 = 1,000 s = 16.7 min`. The queue converts a 60 s stampede into 16.7 minutes of orderly admission; communicate position and ETA.
</details>

---

## Drill 14: Multi-region arithmetic

(a) Capacity: lose one of N regions; maximum utilization before the loss for N = 2, 3, 4; total provisioned capacity as a multiple of demand D. (b) Synchronous majority commit from us-east
with RTTs 80 ms (eu-west) and 170 ms (ap-northeast): commit latency. (c) Async replication lag 150 ms at 2,000 writes/s in each region: acknowledged writes at risk in a region failure. (d) Clock skew of 5 s with LWW:
what is the risk?

<details><summary>Answer</summary>

(a) `(N-1)/N`: 50%, 66.7%, 75%; provisioned `N/(N-1) x D`: 2.0D, 1.5D, 1.33D (versus 2D for a standby pair, plus the standby sits idle). Also check cloud quotas and warm caches in survivors.
(b) A majority of 3 needs one other region: the nearest, 80 ms, so commit takes about one RTT to the nearest (80 ms) plus local processing, not the farthest.
(c) `0.150 s x 2,000/s = 300` writes in flight that have not reached the peer: the RPO of async replication is the lag times the write rate; reconcile them when the region returns or accept the loss
for data classes where that is allowed (profiles, carts).
(d) The region with a clock 5 s ahead wins conflicts for 5 s of any contested write: correct later writes are discarded. Use hybrid logical clocks (physical plus logical counters, bounded drift) or per-key home regions.
</details>

---

## Drill 15: Redraw from memory

Draw: (a) payments three-step flow with the persisted PSP reference, UNKNOWN resolution, and the ledger; (b) the ride-hailing dispatch with CAS on driver state; (c) scheduler dispatcher and worker with leases and
fencing token; (d) the flash-sale admission path (waiting room, cache, conditional update). For each name the invariant and the one failure that would violate it if the mechanism were removed.

<details><summary>Answer</summary>

(a) Intent row and idempotency record committed first; PSP called with a deterministic reference derived from the payment id; outcome plus balanced ledger lines committed in one transaction; timeouts leave
`UNKNOWN`, resolved by querying the PSP with the same reference. Invariants: every ledger transaction sums to zero per currency; each idempotency key maps to one payment. Without the persisted reference a retry creates a
second charge.
(b) Request finds candidates via the geo index, then `UPDATE drivers SET state='OFFERED' WHERE id=? AND state='FREE'`; only the winner of the CAS sends the offer; accept/expire transitions are also CAS. Invariant: a driver has
at most one active offer. Without CAS, two dispatchers offer the same driver simultaneously.
(c) Dispatcher claims due rows with `FOR UPDATE SKIP LOCKED`, sets lease and increments a token; worker heartbeats extend the lease; completion requires the current token. Invariant: each effect applied once. Without
fencing, a paused worker's late completion overwrites the second attempt.
(d) Waiting room admits at a fixed rate with signed tokens; seat-map from cache with single-flight; hold via conditional update `WHERE available >= 1`; reaper returns expired holds. Invariant: sold + held + available = total, never
negative. Without the DB predicate, a gate bug or Redis failover oversells.
</details>
