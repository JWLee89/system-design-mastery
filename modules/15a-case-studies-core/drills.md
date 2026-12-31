# Module 15a drills: estimation and reasoning for the core designs

Sixteen drills. Time yourself (6-10 minutes each), write down assumptions first, then open the answer. All numbers were
computed twice. Peak factor is 3x unless stated; a day is 86,400 s.

---

## Drill 1: Shortener at 10x

The product grows to 1B creates/day with a 100:1 read ratio. Record size 300 B (with indexes). (a) Average and peak create QPS and
redirect QPS. (b) Storage per day and over 5 years before replication. (c) Occupancy of a 7-character base62 space after 5
years; is 7 enough? (d) Occupancy at 8 characters.

<details><summary>Answer</summary>

(a) Creates: `10^9 / 86,400 = 11,574/s` average, `34,722/s` peak. Redirects: `10^11 / 86,400 = 1.157M/s` average, `3.47M/s` peak.
(b) `10^9 x 300 B = 300 GB/day`; 5 years: `300 GB x 1,825 = 547.5 TB` (about 1.64 PB with 3 replicas).
(c) Codes created: `1.825 x 10^12`; space `62^7 = 3.52 x 10^12`; occupancy `51.8%`. Random allocation would retry on average
`1/(1 - 0.518) = 2.07` draws near the end (and over 1.1 on average across the 5 years); it works but collision handling dominates the
hot path; a counter with a keyed bijection avoids collisions entirely, though 52% occupancy still leaves no headroom for growth.
(d) `62^8 = 2.18 x 10^14`; occupancy `0.84%`: use 8 characters at this scale, or lease counters and keep 7 only if growth is limited.
</details>

---

## Drill 2: First duplicate without a conditional insert

Random 7-character codes, drawn independently, and inserted without checking existence. After roughly how many creates do you expect the
first duplicate? What does that imply for the design?

<details><summary>Answer</summary>

Birthday bound: first collision after about `sqrt(pi S / 2)` draws for `S = 62^7 = 3.52 x 10^12`: `sqrt(1.5708 x 3.52e12) = sqrt(5.53e12)
= 2.35M` creates. At 1,157 creates/s that is `2.35M / 1,157 = 2,032 s`, about 34 minutes. So a plain "random and hope" allocator is wrong within the
first hour. Fixes: a conditional insert (unique key) with retry on conflict; a counter-based allocator; or a pre-generated pool.
Always enforce uniqueness in the store, not in the allocator's probability.
</details>

---

## Drill 3: Limiter shards

Peak 500,000 checks/s; each Redis shard sustains 100,000 simple ops/s, or 60,000 Lua check-and-decrement scripts/s. Target 50% utilization.
(a) Shard count with Lua. (b) With local pre-aggregation reducing central ops 5x for heavy keys, assuming 60% of traffic is heavy
and the rest unchanged. (c) What is the first thing that breaks if one tenant is 40% of traffic?

<details><summary>Answer</summary>

(a) Capacity per shard at 50%: `30,000` checks/s; `500,000 / 30,000 = 16.7`, so 17 shards (10 shards only if you accept 83% utilization,
which is too hot for a 2 ms budget).
(b) Heavy traffic: `300,000 / 5 = 60,000`; light: `200,000`; central total `260,000 / 30,000 = 8.7`, so 9 shards.
(c) A 40% tenant is `200,000` checks/s on one key, so one shard (60,000/s max) saturates at 3.3x capacity regardless of how many shards exist;
split the key into sub-buckets or use leases. Hash balancing is irrelevant for a single key.
</details>

---

## Drill 4: Token bucket arithmetic

Rule: 100/s, burst 200, bucket starts full. A client offers 300/s for 10 s, then stops for 2 s, then offers 300/s again. (a) Requests
admitted in the first 10 s. (b) State of the bucket after the idle 2 s. (c) Fixed-window counter (limit 100 per second, windows
aligned to wall seconds): worst-case admits in a span of 1.0 s that straddles a window boundary?

<details><summary>Answer</summary>

(a) Initial burst 200 + refill `100 x 10 = 1,000`, so `1,200` admitted, 1,800 rejected (offered 3,000). The refill during the first
second is already included: with continuous demand the bucket is always drained, admitting exactly the refill rate after the first burst.
(b) After 2 idle seconds the bucket gains `200` tokens, so it is full again (200 = burst). Recovery time = `burst/rate = 2 s`.
(c) The client can send 100 in the last 10 ms of window N and 100 in the first 10 ms of window N+1: `200` admitted in about 20 ms, 2x
the limit; any 1-second span straddling a boundary can admit up to 200. A token bucket admits at most `burst + rate x t` in any interval
`t`.
</details>

---

## Drill 5: Lease error bound

A heavy tenant's rule is 10,000/s with burst 10,000, enforced by 20 limiter nodes each leasing `k` tokens from the central bucket. Maximum
over-admission is `nodes x k` if every node holds an unspent lease when the bucket is drained. (a) Choose `k` so the worst-case error is at
most 5% of burst. (b) How many central operations per second does each node need if it serves 500 checks/s? (c) Compare with a
direct check per request and with a 100/s rule at 20 nodes.

<details><summary>Answer</summary>

(a) `20 x k <= 0.05 x 10,000 = 500` gives `k = 25`.
(b) Each node serves 500 checks/s from leases of 25 tokens: `500 / 25 = 20` lease requests per second per node, `400` central ops/s for 20 nodes.
(c) Direct checks need `10,000` central ops/s (assuming the rule is the offered rate): leases cut it 25x. For a 100/s rule, `k` would
need to be `0.05 x 100 / 20 = 0.25` tokens: less than one, so leases are impossible and you must check centrally (or accept 100%
error). Leases suit heavy keys only.
</details>

---

## Drill 6: Quorum availability

N=3 replicas, each independently unavailable 1% of the time. Compute the probability that at least `k` of 3 are up for `k` = 1, 2, 3. State
write and read availability for (W=1,R=1), (2,2), (3,1), (1,3).

<details><summary>Answer</summary>

Let `u = 0.01`, `a = 0.99`. `P(at least 1 up) = 1 - u^3 = 0.999999`. `P(at least 2 up) = a^3 + 3 a^2 u = 0.970299 + 0.029403 = 0.999702`
(unavailability 2.98e-4). `P(all 3 up) = a^3 = 0.970299` (unavailability 2.97%).
Writes/reads availability: (1,1): both 99.9999%. (2,2): both 99.9702%. (3,1): writes 97.03%, reads 99.9999%. (1,3): writes 99.9999%, reads 97.03%.
In minutes per year (525,600): (2,2) is unavailable `2.98e-4 x 525,600 = 157` min; (3,1) writes `0.0297 x 525,600 = 15,611` min (about 260 h). The (1,1) numbers
assume independent failures and ignore that it gives weak consistency.
</details>

---

## Drill 7: Ring balance and rebalancing time

(a) Standard deviation of per-node load with `V` virtual nodes is roughly `1/sqrt(V)`. What `V` gives about 5%? (b) Adding a 17th node to a 16-node
ring with 30 TB logical data: fraction moved and time to stream at 100 MB/s into the new node. (c) The same with modulo hashing.

<details><summary>Answer</summary>

(a) `1/sqrt(V) = 0.05` gives `V = 400`; `V=128` gives `8.8%`, `V=512` gives `4.4%`.
(b) Moved fraction `1/17 = 5.88%`; data `30 TB / 17 = 1.76 TB`; time `1.76e12 / 1e8 = 17,647 s = 4.9 h`. (Parallel streams from multiple donors help if the
new node's ingest, not the donors, is the limit; 100 MB/s into the new node is the floor.)
(c) `mod`: a key stays put only if `h mod 16 == h mod 17`, which holds for 1/17 of keys, so 16/17 = 94.1% move: 28.2 TB, 16x the consistent-hashing volume, and
every node both sends and receives (a cluster-wide reshuffle instead of one node being filled). This is why mod-N sharding does not scale operationally.
</details>

---

## Drill 8: Fan-out arithmetic

50M posts/day, 200 average followers. (a) Push inserts per second average and peak. (b) A user with 50M followers posts: at 100,000 inserts/s of
fan-out capacity, how long does that post take to fan out, and what happens to other users' posts? (c) A feed read merges K lookups each with p99 of 5
ms; what fraction of reads sees a tail event for K = 10, 50, 200? (d) What per-lookup percentile must be 5 ms for K = 200 so that under 20% of
reads see a tail event?

<details><summary>Answer</summary>

(a) `50M x 200 = 10^10` inserts/day, `115,741/s` average, `347k/s` peak.
(b) `50M / 100k = 500 s` (8.3 minutes) to finish, and with a shared FIFO queue every other post queued behind it waits up to that long. Fix: pull for
celebrities, or separate queues/priority lanes.
(c) `1 - 0.99^K`: K=10: `9.6%`; K=50: `39.5%`; K=200: `86.6%`.
(d) Need `1 - q^200 < 0.2`, so `q > 0.8^(1/200) = 0.99888`: the per-lookup threshold must sit at about the 99.9th percentile (with p99.9 at 5 ms,
`1 - 0.999^200 = 18.1%`). Otherwise hedge requests or cut K.
</details>

---

## Drill 9: Chat capacity

100M DAU; 30% concurrent at peak; 250,000 connections per gateway; heartbeat every 30 s; 40 messages/user/day. (a) Connections and gateways. (b) Heartbeats
per second and how to batch them. (c) A gateway dies: reconnect rate with fixed 1 s retry versus full jitter over 30 s. (d) Group of 1,000 members receiving 100
messages/s: receipt writes per second under per-recipient rows versus watermarks coalesced per second.

<details><summary>Answer</summary>

(a) `30M` connections; `30M / 250k = 120` gateways; plan 180 for reconnect storms and zone loss.
(b) `30M / 30 s = 1M` heartbeats/s. Batch per gateway per second: with 150 gateways, 150 bulk presence refreshes/s, each carrying about 6,700 users
(a pipelined `EXPIRE` or a hash-set per gateway). Per-user commands at 1M/s would saturate a Redis fleet that handles 100k ops/s per shard (10+ shards of pure heartbeat).
(c) Fixed 1 s retry: up to `250,000` connections/s hitting the surviving gateways and the auth service. Full jitter over 30 s: `250,000 / 30 = 8,333`
connections/s. Also each reconnect triggers a history sync read, so the jittered rate is what the data tier sees.
(d) Per-recipient receipt rows: `100 x 1,000 = 100,000` rows/s for one group if everyone acknowledges every message. Watermarks: at most one
integer update per member per second after coalescing: `1,000` updates/s (100x fewer), and typical groups see far fewer because most members are offline.
</details>

---

## Drill 10: Notification provider ceilings

An SMS provider allows 100 messages/s per sender number. A marketing team wants 50M SMS. (a) Duration with one number. (b) Numbers needed to finish in 1
hour. (c) Push: 50M pushes to a provider accepting 20,000/s: duration. (d) Why does the campaign, not the average, size the system?

<details><summary>Answer</summary>

(a) `50M / 100 = 500,000 s = 5.79 days`. (b) `50M / 3,600 s = 13,889/s`; `13,889 / 100 = 139` numbers. (c) `50M / 20,000 = 2,500 s = 41.7 min`.
(d) Average load is 1B/day = 11.6k/s; the campaign offers 83k/s for 10 minutes if submitted in a burst, and it hits provider limits and queues first, so
capacity, queue sizing and isolation (critical not stuck behind bulk) are set by the campaign. Pacing the campaign to the provider ceiling is
a design requirement, not an optimization.
</details>

---

## Drill 11: Head-of-line blocking

One FIFO queue; a bulk campaign of 50M pushes at a provider ceiling of 20,000/s arrives, then an OTP request arrives immediately after. (a) Expected wait of the OTP in the single
queue. (b) With three queues and workers weighted 70/20/10 of 20,000/s, the critical queue's service rate and wait when it receives 50/s. (c) What if critical had to
share one worker pool (no dedicated capacity) and the pool prioritized by pulling critical first?

<details><summary>Answer</summary>

(a) 50M ahead of it: `50M / 20,000 = 2,500 s = 41.7 min`. An OTP valid for 5 minutes is useless.
(b) Critical's dedicated capacity is `70% x 20,000 = 14,000/s` against an arrival rate of 50/s: utilization `0.36%`; wait is essentially service time plus a
tick (tens to hundreds of ms). (c) A shared pool with strict priority also works as long as in-flight bulk calls finish quickly: critical waits for the
longest in-flight bulk call (the provider latency, e.g. up to a second), not the backlog. Reserved capacity plus priority is safest; strict priority alone risks bulk starvation, so cap critical's
rate.
</details>

---

## Drill 12: ID bit budgets and collisions

Snowflake layout: 1 sign, 41 time, 10 worker, 12 sequence. (a) Years of range; IDs per worker per second ceiling. (b) You need 8,192 workers; what
changes? (c) A team assigns worker IDs by random 10-bit draw for 100 instances: probability of at least one collision; for 10 instances. (d) Why is
random-draw worse than a lease?

<details><summary>Answer</summary>

(a) `2^41 ms = 2.199 x 10^12 ms = 69.7 years`; sequence `2^12 = 4,096` IDs per ms, `4.096M` per second per worker.
(b) 8,192 workers need 13 bits for worker: take 3 from the sequence (9 bits = 512 IDs/ms = 512k/s per worker) or from time (38 bits = 8.7 years); pick the sequence
unless you really need 4M/s per node.
(c) Birthday: `1 - prod_{i=0}^{99}(1024 - i)/1024 = 99.3%` for 100 instances; for 10: `4.3%`.
(d) Because any collision silently produces duplicate IDs, with probability that is large at modest fleet sizes. A lease (central registry with expiry and a fencing token) guarantees at most one
live holder.
</details>

---

## Drill 13: Random 64-bit IDs

An ID service draws random 64-bit IDs with no coordination. (a) Probability of at least one duplicate among 1B IDs. (b) For random 122-bit IDs (UUIDv4) after how many IDs is the
collision probability 50%? (c) Why might you still avoid UUIDv4 as a clustered primary key?

<details><summary>Answer</summary>

(a) `n^2 / 2^65 = (10^9)^2 / 3.69 x 10^19 = 2.7%`. Not negligible. (b) 50% at about `2^61 = 2.3 x 10^18` IDs (the standard `~1.18 sqrt(2^122)`); in
practice never. (c) Random keys insert at random positions in the B-tree: page splits, poor cache locality, ~1.5-3x slower bulk inserts and larger indexes (Module 03,
Lab 3). Time-ordered IDs (Snowflake, UUIDv7) append at the right edge.
</details>

---

## Drill 14: Hockey stick

Single server, service rate `mu = 1,000/s`, exponential service and arrivals (M/M/1). Mean waiting time is `rho / (mu - lambda)` and the p99 sojourn (wait plus service) is
`ln(100) / (mu - lambda)`. Compute both at utilizations 0.5, 0.8, 0.9, 0.95, 0.99. What does it say about the limiter-shard target?

<details><summary>Answer</summary>

`mu - lambda = mu (1 - rho)`. Mean wait = `rho / (1000 (1 - rho))` seconds: 0.5: 1 ms; 0.8: 4 ms; 0.9: 9 ms; 0.95: 19 ms; 0.99: 99 ms.
p99 sojourn = `4.605 / (1000 (1 - rho))`: 0.5: 9.2 ms; 0.8: 23 ms; 0.9: 46 ms; 0.95: 92 ms; 0.99: 460 ms. From 0.5 to 0.99 the wait grows 99x for 2x the load.
This model treats a shard as one server with 1 ms service time, so absolute values are too pessimistic for a Redis shard serving 100k ops/s, but the shape is the point:
the same wait multiplier applies to a much smaller service time. To hold a 2 ms p99 budget keep shards near or below 50% utilization. Verify the shape with
`sdm sim queue --arrival-rate L --service-rate 1000 --servers 1 --duration 600s`.
</details>

---

## Drill 15: Retry amplification

A client makes up to 4 attempts (1 + 3 retries), retrying immediately on failure. Each attempt fails independently with probability `p`. (a) Expected attempts per request
for `p = 0.1, 0.5, 1.0`. (b) With a 10% retry budget (retries allowed only up to 10% of first attempts) what is the maximum amplification? (c) Why does amplification
hurt most during an outage?

<details><summary>Answer</summary>

(a) Expected attempts `= (1 - p^4)/(1 - p)`: p = 0.1: `1.111`; p = 0.5: `(1 - 0.0625)/0.5 = 1.875`; p = 1.0: `4`. (b) At most `1 + 0.10 = 1.1x`. (c) During an outage `p` is
near 1, so retries multiply offered load by up to 4x on a system that is already failing and has no capacity to spare; the extra load prevents recovery (metastable failure). Budgets,
backoff with jitter, and circuit breakers bound it.
</details>

---

## Drill 16: Redraw from memory

Without looking, draw: (a) the shortener's redirect and create paths with the click queue; (b) the Dynamo preference list with N=3, W=2, R=2, hinted handoff and read repair; (c) the
hybrid feed write and read paths; (d) the chat send sequence including the ack, the per-conversation owner and the offline push branch. Then list for each the one failure
that hurts most and its mitigation.

<details><summary>Answer</summary>

(a) Edge/LB -> redirect service -> Redis (hit) or sharded mapping store (miss); click event onto a bounded in-memory queue -> Kafka keyed by code -> aggregator -> ClickHouse rollups;
create path -> allocator -> store (conditional insert). Worst failure: cache loss (DB reads jump 1/miss_ratio); mitigation: single-flight, L1, admission control.
(b) Coordinator hashes the key to the ring, sends to the 3 preference-list nodes, returns after 2 acks (write) or 2 responses (read), repairs stale replicas; a down replica's writes go to a
stand-in with a hint. Worst: a replica returns after tombstones were purged; mitigation: tombstone retention above downtime plus repair interval.
(c) Post -> post store + `new-post` topic -> fan-out workers push IDs to followers' timelines for non-celebrities; read = timeline cache + celebrity lists merged by time-ordered ID,
then hydrate. Worst: celebrity burst starving the fan-out queue; mitigation: pull for celebrities, priority lanes.
(d) Device -> gateway -> conversation owner assigns seq, persists, acks the sender, routes to online gateways via the session registry, else push notification; receipts as watermarks.
Worst: two owners; mitigation: lease plus fencing epoch.
</details>
