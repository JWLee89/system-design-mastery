# Module 15a labs: core case studies, scaled-down builds

Nine labs. Labs 1-7 are one scaled-down build-and-measure lab per design in the lesson (URL shortener, rate limiter, Dynamo-style
KV store, news feed, chat, notifications, ID generator; they carry the numbers 15a.1-15a.7 used in the README). Lab 8 is a
paper-and-shell estimation workout; Lab 9 is a failure-variation lab that combines two of your builds under a retry storm.

You build the service in each lab in any language and store you like. The labs specify the observable behavior (HTTP, SQL, files,
metrics) and give you the load, the datasets, the break-it step and the numbers to expect. Do the estimation in the lesson
first, then predict your own results before running each load: write the prediction down, then compare.

Every lab has a falsifiable expectation and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, disk and
Docker VM; judge shapes and ratios, and record exact values in your notebook (date, git SHA, commands, seeds, raw numbers).
**Quick path** = minutes, one laptop; **full path** = the lesson's scale where it fits.

---

## 0. Common setup (do once)

```sh
# From the repo root.
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
sdm gen urls --count 3 --seed 1 && sdm backend --help | head -3
mkdir -p work/m15a && cd work/m15a
docker compose -f ../../infra/compose/postgres.yml up -d --wait     # Postgres 16 on 5432 (app/app/app)
docker compose -f ../../infra/compose/redis.yml     up -d --wait     # Redis 7 on 6379
pg()  { docker compose -f ../../infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
rcli(){ docker compose -f ../../infra/compose/redis.yml exec -T redis redis-cli "$@"; }
```

Conventions: `PORT` is the port of your service; `LB` is `http://localhost:PORT`. Report fields come from `sdm load http --report
json` (`status_counts`, `latency_ms.p50/p99/p999`, `achieved_rps`, `dropped_client`). Open-loop load means latency includes
queueing, so overload shows up honestly; keep `--concurrency` at least 4x `rps x p99` (Little's law) so the client does not
become the bottleneck.

---

## Lab 1 (15a.1): URL shortener: hit ratio, collisions, cache loss

### Goal

Build `POST /v1/urls` and `GET /{code}` over Postgres plus Redis. Measure cache hit ratio against a Zipf trace, check the lesson's
collision arithmetic, and quantify what losing the cache costs.

### Setup

```sh
sdm gen urls  --count 5m --dup-rate 0.1 --seed 101 --out urls.csv           # id,code,long_url,created_at,owner_id (quick path: 1m)
sdm gen trace --kind shortener --rate-per-sec 2000 --duration 120s --seed 102 --out trace.csv
pg -c "CREATE TABLE urls (id bigint, code char(7) PRIMARY KEY, long_url text NOT NULL, created_at timestamptz, owner_id bigint)"
pg -c "\copy urls FROM STDIN WITH (FORMAT csv, HEADER true)" < urls.csv
pg -c "ANALYZE urls; SELECT pg_size_pretty(pg_total_relation_size('urls'))"
head -3 trace.csv                                                            # method, path columns drive the replay
```

Your service: `GET /{code}` answers 302 with `Location`; cache-aside in Redis with TTL 1 h plus random jitter up to 10%, a 404
negative cache of 30 s, and single-flight per code inside the process.

### Tasks

1. **Replay.** `sdm load http --url $LB --trace trace.csv --rps 2000 --duration 120s --warmup 10s --report json --out r1.json`. Record
   p50/p99/p999 and the hit ratio from `rcli info stats | grep keyspace_` (hits/(hits+misses) over the run; use `CONFIG RESETSTAT`
   first).
2. **Cache sizing by simulator.** Extract the codes from the trace's paths, form a key trace, and run
   `sdm gen keys --keyspace 5m --dist zipf:1.0 --count 5m --seed 103 --out keys.csv` then
   `sdm sim cache --policy lru --capacity 100000 --trace keys.csv --sweep "10000,100000,1000000"` for LRU and `2q`. Compare the
   predicted hit ratio with Task 1; explain the gap.
3. **Collision experiment.** Implement hash-and-retry allocation (code = base62 of `hash(url, salt) mod 62^4`, bump the salt on a
   duplicate) for **length 4** (`S = 62^4 = 14,776,336`) and allocate 5M codes into an empty set. Count retries.
4. **301 versus 302.** Add a flag to return 301 and replay a trace with repeated codes from one client using a real HTTP client that
   honors caching (a browser or `curl` with a cookie-less repeated request will not; use a browser's network tab or a caching
   library). Count requests reaching your server for one repeated code.
5. **Stampede.** Pick the hottest code, delete its key from Redis while 2,000 rps flow, and count DB reads for that code with and
   without single-flight (log DB reads per code).

### What to measure

p50/p99/p999; hit ratio; DB reads/s (`pg_stat_statements` or your own counter); retries per allocation; DB reads for the hot code
during the stampede.

### Expected observations

* Hit ratio above 90% on a Zipf trace with a cache holding a few percent of codes (hardware-independent; depends on trace skew:
  the simulator curve is the check). p99 below 20 ms on a laptop when hit ratio is above 90% (hardware-dependent).
* Collisions at length 4: the expected total number of draws to place `n` unique codes into `S` is `S ln(S/(S-n))`, i.e.
  `14,776,336 x ln(14,776,336/9,776,336) = 6.11M`, so about **1.10M retries** (22% extra). The cruder `n^2/(2S)` = 0.85M is the
  low-order approximation; the exact value is the first. The last insert collides with probability 33.8%.
* At length 7 and 182.5B codes (5 years) the occupancy is 5.2%: about 5% of the last creates retry: collision handling is a hot path.
* 301: after the first response the browser serves repeats from its cache: your server sees one request, analytics undercount.
* Single-flight reduces DB reads for the hot code from many (hundreds, equal to concurrent misses) to about 1 per expiry.

### Break it

`docker compose -f ../../infra/compose/redis.yml stop redis` mid-run at 2,000 rps. Observe the p99 and DB reads/s jump (roughly
`1/miss_ratio` times, so 10x at 90% hit ratio) and whether Postgres saturates; then add admission control (a bound on in-flight DB
reads; shed with 503 and `Retry-After`) and rerun to see latency stay bounded. Restart Redis and observe the cold-cache period.

### Reflection

1. What is your SLO for a blocked link to stop redirecting, and what bounds it in your implementation? 2. Which part of the design would you change for 1B creates/day? 3. What happens to the stats if the click queue is full?

### Cleanup

`rm -f urls.csv trace.csv keys.csv; pg -c "DROP TABLE urls"; rcli flushall`

---

## Lab 2 (15a.2): Rate limiter: token bucket, atomicity and over-admission

### Goal

Implement `POST /v1/check` with a Redis-backed token bucket, verify the steady-state admit rate, then demonstrate the race, the
multi-instance over-admission and the fail-open versus fail-closed outcomes.

### Setup

```sh
sdm backend --port 9001 --name upstream &          # protected upstream (any HTTP backend will do)
# Your limiter listens on :PORT, enforces rule "api": 200/s, burst 400, forwards allowed requests to :9001, returns 429 otherwise.
```

### Tasks

1. **Shape.** `sdm load http --url $LB/ --rps-profile "0s:100,20s:100,40s:600,80s:600,100s:100" --duration 110s --report json --out r2.json`
   and read `status_counts` and the per-interval series (`--interval 1s`).
2. **Atomicity.** Implement the check first as `GET tokens; compute; SET tokens` in two round trips, then as a single Lua script.
   Fire 10,000 simultaneous requests at a bucket with burst 1,000 and rate about 0 (`sdm load http --rps 5000 --duration 2s
   --concurrency 1000`); count 2xx.
3. **Two instances, local state.** Run two limiter instances on different ports, each with in-memory buckets, behind one
   `haproxy.yml` or a plain round-robin proxy. Offer 600 rps for 30 s; count admits.
4. **Two instances, shared state.** Move buckets to Redis (Lua) and repeat.
5. **Fixed-window boundary.** Implement a fixed-window counter variant (limit 100 per second) and send 100 requests in the last 50 ms of
   a window and 100 in the first 50 ms of the next; count admits in that 100 ms span. Repeat for the token bucket.
6. **Clock robustness.** Make your limiter use the client-supplied or local clock and step it back 10 s; then use Redis `TIME` and clamp negative elapsed to 0.

### What to measure

Allowed rate per second over time; recovery time after load drops; admits at the race; admits at the window boundary; p99 added latency
(`sdm load` against `/v1/check`).

### Expected observations

* Steady state admits about 200/s while offered load is 600/s; the first ~400 requests above the limit are admitted as burst, and
  recovery to 100% admitted comes about `burst/rate = 2 s` after load drops (the bucket refills).
* Two-round-trip check over-admits under concurrency, often 2-10x the burst on 10,000 simultaneous requests; Lua admits exactly 1,000.
* Two local-state instances admit about 2x the limit (each enforces the whole limit); shared Redis state restores 200/s within a few percent.
* Fixed window admits up to 200 in the 100 ms span (2x the limit); token bucket admits at most its burst plus the refill.
* Local-clock limiter after a 10 s step back: no tokens for 10 s (freeze) or a mass refill, depending on arithmetic; Redis `TIME` plus clamp avoids both.
* Added p99 under 3 ms at 5,000 checks/s in-AZ on a laptop with local Redis (hardware-dependent).

### Break it

Stop Redis. Run the same load twice: fail-open (check errors allow the request) and fail-closed (deny with 503). Count `status_counts`
and the upstream's served count (`GET :9001/__admin/stats`). Then add a local fallback limiter at `rate/instances` and show that
the admit rate stays within 2x of the target while Redis is down.

### Reflection

1. Which rules must be fail-closed, and what is the blast radius if your limiter has a bug? 2. How would you change the design for a tenant that sends 200k rps on one key? 3. Why must retries consume tokens?

### Cleanup

`kill %1; rcli flushall`

---

## Lab 3 (15a.3): Dynamo-style KV store: ring balance, quorums, partitions

### Goal

Use the simulators to size the ring and quorum parameters, then build a 3-node replicated KV store and break it with a partition.

### Setup

```sh
sdm sim shard --help | head -5 ; sdm sim replication --help | head -5    # confirm the simulators are available in your build
sdm gen keys --keyspace 1m --dist zipf:1.1 --read-ratio 0.9 --count 2m --seed 31 --out kv_trace.csv
```

### Tasks

1. **Ring balance.** For `V` in 1, 16, 128, 512: `sdm sim shard --nodes 16 --scheme consistent --vnodes V --keys 10m` (uniform) then with
   `--dist zipf:1.0`. Record max/mean and stddev. Compare with the `1/sqrt(V)` rule.
2. **Moved fraction.** `--add-node` for 16 to 17 nodes at each `V`, and `--scheme mod` for comparison; expected move fraction 1/17 = 5.9% for consistent hashing and 94% for mod.
3. **Quorum math.** `sdm sim replication --replicas 3 --w W --r R --failure-rate 0.01 --duration 1h` for (W,R) in (1,1), (2,2), (3,1), (1,3). Tabulate write availability, read availability and stale-read probability.
4. **Build.** 3 processes (nodes), N=3, coordinator on any node, consistent hashing, W and R per request, version = `(node, counter)` vector or LWW timestamp (choose and document), hinted handoff optional. Load 1M keys using `kv_trace.csv` writes.
5. **Kill a node.** During 5,000 ops/s mixed load with W=2,R=2, `docker kill` (or `kill -9`) one node. Measure the error rate and duration.
6. **Convergence.** Restart it. Measure time until the three replicas hold the same data: export each node's `key,version,value` rows and compare `sdm util checksum` of the three files.
7. **Partition.** Put `sdm proxy --listen :P --upstream HOST:PORT --admin :AP` between node C and its peers (or between one client and two nodes), set `POST /faults {"partition": true}`, write the same key from two clients to different sides at W=1, heal with `DELETE /faults`, and read.

### What to measure

max/mean per V; keys moved; availabilities; errors during the kill and time to zero; convergence time; what the read returns after the partition.

### Expected observations

* Max/mean for uniform keys at V=1: 2-4x; V=16: about 1.3-1.5x; V=128: about 1.1-1.2x; V=512: about 1.05-1.1x. With zipf:1.0 keys the
  hot keys dominate and V stops helping (a single key stays on one node): imbalance of 1.5-3x remains (hardware-independent; seed-dependent).
* Consistent hashing moves close to 1/17 = 5.9% on add; mod moves about 94%.
* (2,2) is both more available than (3,1) for writes and cheaper in latency than (3,3); stale-read probability near zero with R+W>N under independent failures but nonzero with sloppy quorums or failed writes.
* Node kill at W=R=2: a burst of errors during failure detection (up to your timeout, 1-5 s), then 0; zero acknowledged writes lost.
* After restart, convergence within seconds (hints) to a minute (anti-entropy); checksums equal.
* Partition: after healing you observe siblings (vector clocks) or a LWW winner chosen by timestamp. With LWW the other write is silently lost.

### Break it

(a) Use timestamps from two clients whose clocks differ by 30 s (set one client's clock offset) and show the older write wins under LWW. (b) Delete a key while one replica is down, run tombstone GC (purge tombstones after 10 s), bring the replica back and run repair: the deleted key reappears (zombie). Set the GC period larger than downtime plus repair interval and the zombie disappears.

### Reflection

1. Why does R+W>N not give linearizability? Name the three counter-examples. 2. How long does adding a node take at 100 MB/s streaming for 30 TB across 17 nodes? 3. What would you add for compare-and-set on one key?

### Cleanup

Stop the processes and the proxies; `rm -f kv_trace.csv`.

---

## Lab 4 (15a.4): News feed: fan-out arithmetic and the celebrity burst

### Goal

Quantify write amplification from a skewed follower graph, choose the hybrid threshold with data, and watch post-visibility lag
under a celebrity burst.

### Setup

```sh
sdm gen graph --users 1m --avg-follows 100 --followee-skew zipf:1.1 --seed 41 --out graph.csv       # follower_id,followee_id,created_at
pg -c "CREATE TABLE follows (follower_id bigint, followee_id bigint, created_at timestamptz)"
pg -c "\copy follows FROM STDIN WITH (FORMAT csv, HEADER true)" < graph.csv
pg -c "CREATE INDEX ON follows (followee_id); ANALYZE follows"
```

### Tasks

1. **In-degree distribution.**
   `SELECT followee_id, count(*) c FROM follows GROUP BY 1 ORDER BY c DESC LIMIT 10;` Then the share of edges owned by the top 0.1% of accounts, and the number of authors with at least 1k, 10k, 100k followers.
2. **Fan-out simulation.** Assume each of 1M posts is authored by user `u` with probability proportional to `1 + in_degree(u)^0.5` (celebrities post more often but not proportionally). Compute total timeline inserts under pure push, and under hybrid with thresholds 1k, 10k, 100k (followers above the threshold are pulled, not pushed). Plot inserts versus threshold; record the maximum single-post fan-out.
3. **Read cost.** For a sample of 10,000 users compute how many celebrity authors (above 10k followers) they follow; this is the number of pull lookups per feed read in hybrid mode.
4. **Tail at scale.** Compute `1 - 0.99^K` for K = 10, 50, 200 lookups per read where each lookup has p99 5 ms; confirm with a simulation that draws K lognormal latencies and reports the p50 of the maximum.
5. **Build.** `POST /v1/posts`, `GET /v1/feed`, timelines in Redis lists capped at 800, fan-out worker pool on a queue (`kafka.yml`) with hybrid threshold as a flag. Drive `sdm load http --url $LB --trace feed_trace.csv --rps 500 --duration 60s` with `sdm gen trace --kind feed --rate-per-sec 500 --duration 60s --seed 42 --out feed_trace.csv`.
6. **Celebrity burst.** Create a user with 50,000 followers; mid-run post once. Measure post-to-visible latency for ordinary users posting during the following 60 s with the threshold off (pure push) and on (hybrid, threshold 10k).

### What to measure

Inserts per threshold; per-post maximum fan-out; pull lookups per read; feed p99; post-to-visible p99 (probe: post with a unique marker, poll a follower's feed).

### Expected observations

* A tiny fraction of accounts (well under 1%) owns a large share (tens of percent) of edges; the maximum single-post fan-out is
  in the hundreds of thousands at 1M users and `zipf:1.1`.
* Hybrid at 10k reduces total inserts several-fold versus pure push, with the factor set by skew; thresholds below 1k remove little extra.
* K lookups at p99 5 ms: 10 -> 9.6% of reads see a tail event, 50 -> 39.5%, 200 -> 86.6%. The simulated p50 of the max rises with K.
* Burst without hybrid: ordinary posts are delayed behind the celebrity's 50,000 inserts by `50,000 / worker throughput` seconds (5 s at 10k inserts/s); with hybrid the delay is negligible.

### Break it

Flush the timeline Redis (`rcli flushall`) at 500 reads/s and measure the cold-start rebuild: feed p99 and database reads. Add a rebuild rate limit and a degraded (shorter) feed, then compare.

### Reflection

1. Why is "celebrities are big" not a complete reason to pull? 2. What breaks when a user unfollows 10,000 accounts? 3. How would ranking change the data you store in the timeline?

### Cleanup

`pg -c "DROP TABLE follows"; rcli flushall; rm -f graph.csv feed_trace.csv`

---

## Lab 5 (15a.5): Chat: ordering, receipts, presence and reconnects

### Goal

Show per-conversation ordering with a sequencer, watermark receipts, TTL-based presence, and measure a reconnect storm.

### Setup

```sh
sdm gen messages --rooms 100k --users 1m --room-skew zipf:1.1 --count 20m --seed 51 --out msgs.csv    # id,room_id,sender_id,ts,body_len,body (quick path: 2m)
sdm gen trace --kind chat --rate-per-sec 2000 --duration 120s --seed 52 --out chat_trace.csv
```

### Tasks

1. **Hot rooms.** Load messages into Postgres (`room_id, seq` primary key) or compute with `awk`/SQL: top 10 rooms' share of messages, p99 messages per room, and the largest room. Decide your partition split rule.
2. **Sequencer.** Assign `seq = last_seq + 1` per conversation in a single-owner process (or a Redis `INCR`), persist `(conv, seq)` with a unique constraint. Test: 50 clients send concurrently to one room; the stored sequence has no gaps or duplicates.
3. **Idempotent send.** Add `UNIQUE (conv_id, client_msg_id)`. Send the same message 100 times; one row.
4. **Receipts.** Implement `delivered_upto` and `read_upto` per membership. Compare rows written for a 500-member group message under per-recipient receipts (500 rows) versus watermarks (up to 500 integer updates, but coalesced; batch them per second).
5. **Presence.** Redis key `presence:{user}` with TTL 90 s, refreshed in batches per gateway every 30 s. Measure heartbeats/s for N simulated clients (script with `sdm load tcp --addr HOST:PORT --payload-file hb.txt` against your gateway echo path) and the time for a crashed client to read as offline.
6. **Gateway capacity.** `sdm load tcp --addr HOST:PORT --payload-file F --rps R --duration 60s` against a gateway to find where connection or throughput ceilings appear (open-file limits; memory per connection).
7. **Reconnect storm.** Hold 20,000 connections (if your tooling allows), kill the gateway, restart, and measure the time until all reconnect and sync via `GET /v1/conversations/{id}/messages?after_seq=`; try fixed 1 s retry versus exponential backoff with full jitter on a 30 s window.

### What to measure

Hot-room share; gaps/duplicates (should be 0); rows per message; heartbeat ops/s; time-to-offline; reconnect completion time and peak connection rate.

### Expected observations

* Zipf:1.1 over 100k rooms puts a large fraction (30-60%) of all messages in the top 1% of rooms; the max room defines the bucketing need.
* Sequencer with unique constraint: no gaps among acknowledged messages; any gap you see comes from a rejected insert whose seq was consumed; decide to tolerate gaps or use a transaction.
* Watermarks cost one integer update per member rather than one row per message; per-message receipts cost O(messages x members).
* 30M connections at 30 s heartbeats is 1M heartbeats/s; batched per gateway and per second, that is a few hundred bulk writes per second at 120-180 gateways.
* Presence reads offline 60-90 s after a crash (TTL), clean disconnects flip within a second.
* A fixed 1 s retry after a gateway death produces a peak connection rate near `connections / 1 s` (for 250k connections, 250k/s); full jitter over 30 s gives about `250,000/30 = 8,333` connections per second.

### Break it

Run two message-service instances that both believe they own a conversation (stop honoring leases). Send from both and show duplicate seqs or forks. Add a fencing epoch to the write (`WHERE epoch = :current`) and show the stale owner's writes are rejected.

### Reflection

1. Why can timestamps not order messages? 2. What does the gateway do with a message for a user whose gateway entry is stale? 3. Which receipts would you drop for groups above 100 members, and why?

### Cleanup

`rm -f msgs.csv chat_trace.csv`

---

## Lab 6 (15a.6): Notifications: priorities, dedup, breakers

### Goal

Show head-of-line blocking with a single queue versus separate queues, dedup under retries, and circuit-breaker behavior against a failing provider.

### Setup

```sh
docker compose -f ../../infra/compose/kafka.yml up -d --wait                # Redpanda on 9092
sdm backend --port 9101 --name sms-a &  sdm backend --port 9102 --name sms-b &
curl -s -XPOST localhost:9101/__admin/config -d '{"latency_ms":{"dist":"lognormal","mean":150,"p99_factor":5},"max_concurrent":50,"queue_len":100}'
echo '{"user_id":7,"template":"otp","channels":["sms"],"priority":"critical"}' > n.json
```

Your intake accepts `POST /v1/notifications` with an `Idempotency-Key`, writes to topics `critical`, `transactional`, `bulk`, and workers
call the provider (try `rpk topic create` through the Redpanda container).

### Tasks

1. **Single queue.** All priorities in one FIFO topic with a priority field. Offer `--rps-profile "0s:200,30s:5000,60s:200"` for 90 s with 5% critical. Record critical end-to-end p99 (intake timestamp to provider receipt).
2. **Separate queues.** Three topics, workers weighted (e.g., 70/20/10 dedicated worker pools). Repeat.
3. **Provider ceiling.** The provider handles `max_concurrent / mean = 50 / 0.15 s = 333/s`. Compare with the offered 5,000/s and compute how long the bulk backlog takes to drain.
4. **Dedup.** Send each of 10,000 requests twice with identical `Idempotency-Key` (concurrently, 2 clients). Count provider receipts. Test the race (two simultaneous first attempts) using `SET NX` with TTL 24 h.
5. **Breaker.** `POST :9101/__admin/config {"error_rate":0.5}` then `{"fail_mode":"hang"}`. Observe retries, breaker state, queue age. Add failover to `:9102` and confirm it engages.
6. **Frequency cap.** 100 users, 10,000 attempts, cap of 3/day: verify exactly 300 sent, using an atomic counter with expiry.

### What to measure

Critical p99 by design; provider receipts versus accepted; retries per notification; breaker open time; queue age; accepted = delivered + DLQ + suppressed (the invariant).

### Expected observations

* Single FIFO: critical latency tracks bulk backlog age (tens of seconds to minutes during the surge); separate queues: under 3-5 s while bulk waits.
* The surge offers up to 5,000/s against about 333/s of provider capacity: 60 s of surge creates ~280k backlog that drains in several minutes; the lab is about isolation and pacing, not throughput.
* Dedup via an atomic set-if-absent gives exactly one delivery per key; a non-atomic check-then-set leaks a few duplicates under concurrency.
* Breaker opens within a few seconds at 50% errors, backlog age grows but is bounded; after recovery, half-open probes close it; nothing is lost (invariant holds).

### Break it

Kill the worker mid-send (after the provider accepted but before the ack to the queue). Show the notification is delivered twice on redelivery, and implement a provider-side idempotency key to prevent it, or document that at-least-once with no provider dedup cannot be fixed.

### Reflection

1. Why can you not guarantee exactly-once to an SMS aggregator? 2. When is dropping `bulk` during an outage right? 3. What is the size of the quiet-hours deferral queue at 9 PM for 50M users across time zones?

### Cleanup

`kill %1 %2; docker compose -f ../../infra/compose/kafka.yml down -v; rm -f n.json`

---

## Lab 7 (15a.7): ID generator: uniqueness, order and clock faults

### Goal

Build a Snowflake-style generator, verify uniqueness at 10M IDs, then inject worker-id collisions and clock regressions.

### Setup

Layout: 1 sign bit, 41 bits milliseconds since a custom epoch, 10 bits worker id, 12 bits sequence. Behind HTTP: `GET /v1/ids?count=100` returns one ID per line. Run 8 instances with worker ids 0-7.

### Tasks

1. **Bit budget.** On paper: how many years does 41 bits cover, how many IDs per ms per worker, and what changes if you take 3 bits from the sequence for the worker field.
2. **Uniqueness at scale.** `sdm load http --url "http://localhost:PORT/v1/ids?count=100" --rps 2000 --duration 60s --out ids_run.json` against a balancer across the 8 instances; collect all IDs (your service can also write them to a file). Check `sort -n ids.txt | uniq -d | wc -l` is 0 for at least 10M IDs.
3. **Near-sortability.** Fraction of adjacent pairs by arrival order that are inverted; single node: 0; 8 nodes: small and bounded by about 1 ms of skew.
4. **Index locality.** In Postgres insert 5M rows with UUIDv4 versus time-ordered bigint keys; compare insert time, table-plus-index size and blocks read (`pg_statio_user_tables`).
5. **Throughput.** In-process generation per instance, with and without a mutex, in IDs/s.

### What to measure

Duplicates; inversion rate; IDs/s; insert time and size by key type.

### Expected observations

* 41 bits is 2^41 ms = 69.7 years; 4,096 IDs per ms per worker (4.096M/s); 10 bits = 1,024 workers.
* Zero duplicates. Inverted adjacent pairs among 8 nodes at 2,000 rps: a fraction on the order of a few percent at most, from arrival-order jitter, not clock skew.
* UUIDv4 keys: 1.5-3x slower bulk insert and a larger index than time-ordered keys at 5M rows, and the gap widens once the index exceeds shared buffers (hardware-dependent).
* In-process throughput in the millions per second per instance.

### Break it

(1) Start two instances with the same worker id: count duplicates (expect many once both issue in the same ms). (2) Add an admin endpoint that shifts the clock back 3 ms and then 50 ms: the generator should wait out small regressions and refuse large ones (error plus metric). (3) Restart within one millisecond with and without persisting the last timestamp: show duplicate sequences without persistence. (4) Pause a process longer than its worker-id lease and show it stops issuing (fencing).

### Reflection

1. Why is a worker id from hostname hash unsafe? 2. How does UUIDv7 differ in uniqueness assumptions? 3. When do you need gap-free numbers, and why does a Snowflake not provide them?

### Cleanup

`rm -f ids.txt ids_run.json; pg -c "DROP TABLE IF EXISTS t_uuid4, t_ordered"`

---

## Lab 8: Estimation workout with sanity checks against ceilings

### Goal

Produce one-page estimates for the seven designs from their requirements, then sanity-check each against what one node can do, using `sdm sim queue` and short load tests where possible.

### Setup

None beyond `sdm`. Work in a spreadsheet or a script. Write the assumptions column before the results.

### Tasks

1. For each design list: peak QPS (peak factor 3), storage per record and per year, cache size for a 95% hit ratio, and the number of nodes using explicit per-node ceilings (state them: for example one Redis shard 100k ops/s, one Postgres primary 10-30k simple inserts/s, one 8-core app instance 25k simple requests/s; replace with your measured values from labs 1-7).
2. Verify one ceiling by measurement: `sdm backend --port 9200 --name base` and `sdm load http --url http://localhost:9200/ --rps 20000 --duration 30s --concurrency 512 --report json`; find the rps where p99 breaks 10 ms.
3. Use `sdm sim queue --arrival-rate 800 --service-rate 1000 --servers 1 --duration 600s` and again at 950 and 990: show the hockey-stick of p99 wait time with utilization 0.8, 0.95, 0.99. Apply it to the limiter shards (why 50% target utilization).
4. Recompute shortener creates per day to code-space occupancy at 1, 3 and 5 years and the collision probability of the last insert.
5. For the feed compute inserts per second for pure push at 50M posts/day and 200 average followers, and the celebrity case with 50M followers over 5 s (and over 500 s).
6. For chat compute gateway count for 30M connections at 250k per gateway, heartbeat rate, and storage per year with 3 replicas.

### What to measure

Each estimate with units; the one ceiling you measured; the queue-simulator percentiles.

### Expected observations

(Recompute twice and compare.) Shortener: 100M/day is 1,157/s; 5-year occupancy 182.5B / 62^7 = 5.18%. Feed push: 50M x 200 = 10B inserts/day = 115,741/s avg, about 347k/s at peak; celebrity: 50M / 5 s = 10M/s (unattainable) or 100k/s over 500 s. Chat: 30M / 250k = 120 gateways; 30M / 30 s = 1M heartbeats/s; 4B x 200 B = 800 GB/day, 292 TB/year, 876 TB with 3 replicas. Queue simulator: waiting time rises by well over 10x between utilization 0.8 and 0.99. `sdm backend` ceiling depends on your machine: tens of thousands of rps on a modern laptop.

### Break it

Change the traffic assumption by 3x on each design and mark which designs change architecture (not just node counts).

### Reflection

1. Which estimate would you re-measure first in production? 2. Which design has an external ceiling that dominates (notifications SMS)?

### Cleanup

`kill %1`

---

## Lab 9: Failure variations: retry storm across limiter and shortener

### Goal

Combine your lab 1 shortener and lab 2 limiter behind a fault-injecting proxy and measure how retries amplify load, and what stops the amplification.

### Setup

Topology: `sdm load` -> limiter (:8080, rule 500/s burst 1000) -> `sdm proxy --listen :8081 --upstream HOST:SHORTENER_PORT --admin :8091` -> shortener (PORT) -> Postgres via `sdm proxy --listen :6543 --upstream localhost:5432 --admin :8092` (point the shortener's DB URL at 6543).

### Tasks

1. Baseline: `sdm load http --url http://localhost:8080 --trace trace.csv --rps 400 --duration 60s --report json`.
2. Add `latency_ms: 300` on the DB proxy: `curl -XPOST localhost:8092/faults -d '{"latency_ms":300,"jitter_ms":50}'`. Observe p99, in-flight and DB connections.
3. Make clients retry (a wrapper that retries on timeout 3 times immediately). Measure offered load versus unique requests (retry amplification factor).
4. Add jittered exponential backoff and a retry budget (retries limited to 10% of requests). Compare.
5. Set the proxy to `drop_rate: 0.3` and then `blackhole: true`; record the time for your service to fail fast (timeouts), and whether the limiter protects the shortener.
6. Clear faults (`curl -XDELETE localhost:8092/faults`) and measure recovery time to baseline p99 (thundering herd).

### What to measure

Retry amplification; p99 over time (`--interval 1s`); DB connection count; time to recover.

### Expected observations

* 300 ms of DB latency with a 30-connection pool caps throughput at `30 / 0.3 s = 100` DB ops/s; with 90% hits you serve about 1,000 rps before queueing; at 400 rps most requests still pass, but any cache loss moves the knee below the offered load.
* Immediate retries with 3 attempts multiply offered load up to 4x exactly when the system is slowest; the limiter then rejects, and clients retry the 429s too.
* Backoff plus budget reduces amplification to under 1.2x; the system recovers in seconds instead of minutes.
* Blackhole: requests wait for timeouts, so lower timeouts are essential; connections pile up until the pool is exhausted.

### Break it

Remove all timeouts in the shortener and blackhole the database: observe thread or connection exhaustion and that the failure spreads to cache hits (shared worker pool).

### Reflection

1. Where in your stack should the retry budget live? 2. How would a circuit breaker change the timeline? 3. Which failure do you test in staging first?

### Cleanup

Stop the proxies and services; `rcli flushall`.

---

## Tool requests

* `sdm gen trace --kind shortener --zipf S --keyspace-from-file urls.csv`: make trace paths reference codes from a generated corpus so a replay matches your loaded data (Lab 1 currently depends on the trace's own key universe).
* IMPLEMENTED: `sdm load http --retry N --retry-backoff exp:100ms --retry-budget 10%`: client-side retry policy for Lab 9.
* `sdm load ws` (WebSocket, N connections, message rate, reconnect with jitter) for Lab 5.
* `sdm gen graph --out-degree-file` and `--post-rate-by-degree` to produce the posts side of Lab 4.
* `sdm sim cache --policy tinylfu` and a `--trace-from-paths` helper that extracts the key column from `gen trace` output.
* `sdm util ids-check FILE` (duplicates, inversions, monotonic per worker) for Lab 7.
