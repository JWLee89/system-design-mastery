# Cheatsheet

One-stop reference. Numbers are approximate, order-of-magnitude values for modern server hardware and typical
cloud networks. They vary by hardware, cloud and configuration: when it matters, measure on your own machine
(module 00 and 02 labs show how) and write your numbers in the "Mine" column of your notes.

## 1. Latency numbers every designer should know

| Operation | Approx. time | Notes |
|---|---|---|
| L1 cache reference | 0.5-1 ns | |
| Branch misprediction | 3-5 ns | |
| L2 cache reference | 3-5 ns | |
| L3 cache reference | 10-40 ns | |
| Mutex lock/unlock (uncontended) | 15-50 ns | Contended: microseconds, plus context switches |
| Main memory reference | 80-120 ns | NUMA remote: up to ~2x |
| Compress 1 KB (fast codec, e.g. LZ4/Snappy) | 1-5 us | |
| Send 1 KB over 1 Gbps link (serialization) | ~8 us | 1 KB x 8 bits / 1 Gbps |
| Read 1 MB sequentially from memory | 10-50 us | ~20-100 GB/s |
| SSD (NVMe) random read, 4 KB | 20-100 us | SATA SSD: 80-200 us |
| Round trip within a data center / same AZ | 100-500 us | Cross-AZ in a region: 0.5-2 ms |
| Read 1 MB sequentially from NVMe SSD | 150-500 us | 2-7 GB/s |
| `fsync` on NVMe (with power-loss protection) | 50-500 us | Consumer SSD without PLP: 1-10 ms or more. Measure; it bounds commit rate |
| Hard disk seek | 5-10 ms | |
| Read 1 MB sequentially from HDD | 4-10 ms | 100-250 MB/s |
| TCP handshake (1 RTT) + TLS 1.3 handshake (1 RTT) | 2 x RTT | TLS 1.2: 2 RTT; resumption/0-RTT lowers it |
| Round trip same continent (e.g. US east-west) | 40-80 ms | |
| Round trip US East - Europe | 70-100 ms | |
| Round trip US - Asia / Europe - Asia | 130-250 ms | Speed of light in fiber is ~200,000 km/s, a hard floor |
| DNS lookup (cache miss, recursive) | 20-120 ms | Cache hit: under 1 ms |
| Read 1 MB over a 1 Gbps link | ~8 ms | Plus RTT and slow start |
| Spinning up a new container / VM | 0.5-5 s / 10-60 s | Instance start dominates autoscaling reaction time |

Rules derived from the table:

* Memory is ~100-1000x faster than an SSD random read, which is ~1000x faster than a cross-region round trip.
  A cache hit that avoids a network hop usually saves 1-3 orders of magnitude.
* Sequential access beats random access at every level, by 10-100x or more on disks.
* Network round trips dominate: count them. A page that makes 20 sequential 1 ms calls costs 20 ms before
  doing any work.
* Round trips across regions cost 50-250 ms each: avoid chatty protocols across regions.

## 2. Throughput and bandwidth

| Thing | Approx. rate |
|---|---|
| 1 Gbps | 125 MB/s (practical ~110-118 MB/s with TCP/IP overhead) |
| 10 Gbps | 1.25 GB/s |
| 100 Gbps | 12.5 GB/s |
| HDD sequential | 100-250 MB/s |
| SATA SSD sequential | 400-550 MB/s |
| NVMe SSD sequential | 2-7 GB/s |
| Memory bandwidth per socket | 50-300 GB/s |
| Bits vs bytes | 8 bits per byte: network in bits/s, storage in bytes/s |

Order-of-magnitude single-node capacities (strongly workload-dependent; measure with `sdm` and your stack):

| Component | Rough ceiling | What usually limits it |
|---|---|---|
| Simple HTTP handler, one core | 1k-20k req/s (framework and language dependent) | CPU, serialization, syscalls |
| Redis, single instance | 50k-150k ops/s without pipelining; ~1M with pipelining | Single thread, network |
| PostgreSQL, indexed point reads on cached data | 10k-100k QPS per server | CPU, connections, lock contention |
| PostgreSQL, OLTP writes with durable commit | 2k-20k TPS per server | WAL fsync, contention |
| Kafka/Redpanda, one partition | 10-50 MB/s typical write | Disk, replication |
| Kafka/Redpanda, one broker | 100s of MB/s | Disk and network |
| NGINX/HAProxy, one core, small responses | 20k-50k req/s | CPU, TLS |

## 3. Time and size conversions

| Quantity | Value |
|---|---|
| Seconds per day | 86,400 (~10^5 for estimation) |
| Seconds per month (30 d) | 2.592 million (~2.6 x 10^6) |
| Seconds per year | 31.5 million (~3 x 10^7) |
| 1 million requests per day | ~12 QPS average |
| 100 million requests per day | ~1,160 QPS average |
| 1 billion requests per day | ~11,600 QPS average |
| Peak-to-average ratio | 2-5x for consumer apps (use 3 unless you know better); 10x+ for event-driven spikes |
| Powers: KB / MB / GB / TB / PB | 10^3 / 10^6 / 10^9 / 10^12 / 10^15 bytes (use binary KiB=1024 when it matters) |
| 2^10, 2^20, 2^30, 2^40 | ~1 thousand, million, billion, trillion |

Conversions in practice:

```
QPS_avg        = requests_per_day / 86,400
QPS_peak       = QPS_avg x peak_factor
Storage/year   = records_per_day x bytes_per_record x 365 x replication_factor x (1 + index_overhead)
Bandwidth_out  = QPS x average_response_bytes x 8   (bits per second)
Servers        = ceil(QPS_peak / (per_server_QPS x target_utilization)) + redundancy
```

Typical record sizes for estimation: a tweet-like record ~300 B with metadata; a user row ~0.5-1 KB; an
event log line ~200-500 B; a photo 200 KB-3 MB; a minute of video at 1080p ~ 50-100 MB; an index entry ~
(key size + 8-16 B). Add 20-100% overhead for indexes, row headers and bloat.

Worked example: 50M DAU, each posts 2 items/day at 1 KB: 100M items/day = 100 GB/day raw = 36.5 TB/year; with
3x replication 110 TB/year; average write QPS = 1,160, peak ~3,500.

## 4. Formulas

### Little's law and utilization

* **Little's law:** `L = lambda x W`. Average items in system = arrival rate x average time in system. Holds
  for any stable system and also for any sub-part (the queue alone, the servers alone). Use it to derive
  concurrency: 2,000 req/s x 0.050 s = 100 requests in flight; connection pool and thread sizing follow from this.
* **Utilization law:** `U = X x S` (throughput x mean service time per server). For c servers, `rho = lambda / (c x mu)`.
* **Forced flow / bottleneck law:** max throughput = 1 / (largest service demand per request on any single resource).

### M/M/1 (Poisson arrivals, exponential service, one server)

With `lambda` = arrival rate, `mu` = service rate (1 / mean service time S), `rho = lambda / mu < 1`:

| Quantity | Formula |
|---|---|
| Mean number in system | `L = rho / (1 - rho)` |
| Mean time in system (response) | `W = 1 / (mu - lambda) = S / (1 - rho)` |
| Mean wait in queue | `Wq = rho x S / (1 - rho)` |
| Response time percentile | `P(T > t) = exp(-(mu - lambda) t)`, so `p99 = ln(100) x W ~ 4.6 W`, `p50 ~ 0.69 W` |

Hockey stick (response time as multiple of service time S, M/M/1):

| Utilization rho | 0.5 | 0.7 | 0.8 | 0.9 | 0.95 | 0.99 |
|---|---|---|---|---|---|---|
| W / S | 2 | 3.3 | 5 | 10 | 20 | 100 |
| p99 / S | 9 | 15 | 23 | 46 | 92 | 460 |

### M/G/1 (general service times)

Pollaczek-Khinchine: `Wq = (rho / (1 - rho)) x ((1 + Cs^2) / 2) x S`, where `Cs` is the coefficient of
variation of service time (1 for exponential, 0 for constant, larger for heavy tails). Variance in service
time makes queues longer: halving variance halves queueing delay.

### M/M/c and Erlang (note)

For `c` identical servers with offered load `a = lambda / mu` (in Erlangs) and `rho = a / c < 1`, the probability
an arrival must wait is given by the **Erlang C** formula; mean wait is `Wq = C(c, a) x S / (c x (1 - rho))`.
Pooling servers behind one queue is much better than separate queues: at the same utilization, M/M/c waits are
far shorter than c separate M/M/1 queues. **Erlang B** gives the blocking probability for a system with no
queue (loss system), e.g. a connection limit with immediate rejection. Do not compute these by hand: use
`sdm sim queue` (M/M/c, M/G/c, M/M/c/K) or a script.

### Other useful relations

| Concept | Formula or rule |
|---|---|
| Amdahl's law | `Speedup(N) = 1 / (s + (1 - s) / N)`, with serial fraction s |
| Universal Scalability Law | `C(N) = N / (1 + alpha (N - 1) + beta N (N - 1))` |
| Bandwidth-delay product | `BDP = bandwidth x RTT` (bytes in flight needed to fill the pipe) |
| Availability of serial components | product of availabilities: 0.999 x 0.999 = 0.998 |
| Availability of parallel (redundant) | `1 - product of (1 - a_i)`: two 99% replicas: 99.99% (if independent) |
| Availability from repair | `A ~ MTBF / (MTBF + MTTR)` |
| Tail at scale | P(request slow) with fan-out n: `1 - (1 - p)^n`; at p = 1% and n = 100, 63% of requests see at least one slow call |
| Bloom filter false-positive | `p ~ (1 - e^(-kn/m))^k`; about 10 bits per key gives ~1% with k = 7 |
| Birthday bound (ID collisions) | collision probability ~ `n^2 / (2 x 2^b)` for n random b-bit IDs |
| Zipf frequency | `f(k) ~ 1 / k^s` normalized; s ~ 0.8-1.2 for web traffic |
| Retry amplification | with r retries at failure probability p: expected attempts `(1 - p^(r+1)) / (1 - p)`; stacked layers multiply |
| Consistent hashing moves | adding the (N+1)-th node moves ~ 1/(N+1) of keys; `hash mod N` moves ~ N/(N+1) |

A tiny helper that implements two of these (compiles with `rustc --edition 2024`):

```rust
/// Back-of-envelope helpers matching the formulas above.
fn mm1_mean_sojourn_ms(lambda: f64, mu: f64) -> Option<f64> {
    // W = 1 / (mu - lambda); valid only while rho < 1. Rates are per second.
    if lambda >= mu { None } else { Some(1000.0 / (mu - lambda)) }
}

fn servers_needed(peak_qps: f64, per_server_qps: f64, target_util: f64) -> u32 {
    (peak_qps / (per_server_qps * target_util)).ceil() as u32
}

fn main() {
    // 100 ms mean service time -> mu = 10/s. At 9 req/s, rho = 0.9 and W = 10 x S = 1 s.
    for lambda in [5.0, 9.0, 9.9] {
        println!("lambda={lambda}: W={:?} ms", mm1_mean_sojourn_ms(lambda, 10.0));
    }
    // 12,000 peak QPS, 800 QPS/server, run at 60% utilization -> 25 servers.
    println!("servers = {}", servers_needed(12_000.0, 800.0, 0.6));
}
```

## 5. Availability nines

| Availability | Downtime per year | Per 30-day month | Per week |
|---|---|---|---|
| 90% (one nine) | 36.5 days | 72 h | 16.8 h |
| 99% (two nines) | 3.65 days (87.6 h) | 7.2 h | 1.68 h |
| 99.9% (three) | 8.76 h | 43.2 min | 10.1 min |
| 99.95% | 4.38 h | 21.6 min | 5.04 min |
| 99.99% (four) | 52.6 min | 4.32 min | 1.01 min |
| 99.999% (five) | 5.26 min | 25.9 s | 6.05 s |
| 99.9999% (six) | 31.5 s | 2.59 s | 0.6 s |

Error budget = (1 - SLO) x window. A 99.9% monthly SLO allows 43.2 minutes of full outage, or an equivalent
number of failed requests. Dependencies multiply: five dependencies at 99.9% each, all required, give about
99.5% at best.

## 6. Quorum rules

| Rule | Meaning |
|---|---|
| Majority quorum | `floor(N/2) + 1` nodes |
| Consensus (crash-fault) | Needs a majority; tolerates `f` failures with `N = 2f + 1` |
| Byzantine fault tolerance | `N = 3f + 1` |
| Overlapping read/write quorums | `R + W > N` makes every read quorum intersect every write quorum |
| No conflicting concurrent writes | `W > N/2` (two write quorums must intersect) |
| Strong read with minimum write cost | `W = N, R = 1`: writes block if any replica is down |
| Fast reads and writes, weak guarantees | `R = 1, W = 1`: eventual consistency |

| N | Majority | Failures tolerated (consensus) | Typical (R, W) for R+W>N |
|---|---|---|---|
| 1 | 1 | 0 | (1, 1) |
| 3 | 2 | 1 | (2, 2) |
| 5 | 3 | 2 | (3, 3) or (1, 5) or (2, 4) |
| 7 | 4 | 3 | (4, 4) |

Caveat: `R + W > N` gives a real-time guarantee only with strict quorums, no sloppy quorums or hinted handoff,
and attention to concurrent writes and clock-based conflict resolution (last-write-wins can still lose
updates). It is not linearizability by itself.

## 7. Isolation level anomaly matrix

"Possible" means the anomaly can occur at that level. Implementation details differ between databases:
check yours (PostgreSQL "repeatable read" is snapshot isolation; MySQL/InnoDB repeatable read differs).

| Level | Dirty read | Non-repeatable read | Phantom | Lost update | Read skew | Write skew |
|---|---|---|---|---|---|---|
| Read uncommitted | Possible | Possible | Possible | Possible | Possible | Possible |
| Read committed | Prevented | Possible | Possible | Possible | Possible | Possible |
| Repeatable read (ANSI, lock-based) | Prevented | Prevented | Possible | Prevented | Prevented | Prevented* |
| Snapshot isolation (PostgreSQL repeatable read) | Prevented | Prevented | Prevented for snapshot reads | Prevented (first committer wins, error on conflict) | Prevented | **Possible** |
| Serializable (2PL or SSI) | Prevented | Prevented | Prevented | Prevented | Prevented | Prevented |

\* With long read locks. Check your engine's behavior.

Definitions:

* Dirty read: read of uncommitted data. Non-repeatable read: same row read twice, different value.
* Phantom: same predicate query returns different set of rows. Lost update: two read-modify-write cycles, one overwrites the other.
* Read skew: reads see inconsistent snapshots across rows. Write skew: disjoint writes violate an invariant checked via reads.

## 8. Consistency model hierarchy

From strongest to weakest (each implies the ones below, except where noted):

```
Strict serializability (serializable + linearizable; Spanner's external consistency)
   |
Linearizability (single-object, real-time)         Serializability (multi-object transactions, no real-time)
   |
Sequential consistency (one global order respecting each client's program order)
   |
Causal consistency (cause precedes effect; concurrent writes may be seen in different orders)
   |
Session guarantees: read-your-writes, monotonic reads, monotonic writes, writes-follow-reads
   |
Eventual consistency (replicas converge when writes stop)
```

Linearizability and serializability are incomparable: neither implies the other. Strict serializability is both.

## 9. Delivery semantics

| Semantics | Mechanism | Duplicates | Loss | Typical use |
|---|---|---|---|---|
| At-most-once | Send, do not retry; ack before processing | No | Possible | Metrics, telemetry, best-effort notifications |
| At-least-once | Retry until acked; ack after processing | Possible | No | Default for queues and logs; requires idempotent consumers |
| Exactly-once (effect) | At-least-once + idempotent consumer (dedup keys, upserts) or transactional read-process-write | Suppressed | No | Payments, ledgers, counters |

Ordering: per-partition or per-key only, unless one consumer reads one queue. A retry can reorder messages.

## 10. Cache patterns

| Pattern | Read path | Write path | Pros | Cons |
|---|---|---|---|---|
| Cache-aside | App checks cache, loads DB on miss, populates | Write DB, invalidate (or update) cache | Simple, resilient to cache loss | Stale window; stampedes; race between fill and invalidate |
| Read-through | Cache loads from DB itself | n/a | Centralized loading, easier dedup | Cache is a critical dependency |
| Write-through | As read-through | Write cache and DB synchronously | Cache always fresh | Write latency; caches unread data |
| Write-back (behind) | As above | Write cache; flush to DB asynchronously | Fast writes, batching | Data loss on cache failure; complexity |
| Write-around | Cache-aside reads | Write DB only | Avoids polluting cache with write-once data | First read after write misses |
| Refresh-ahead | Cache reloads hot keys before expiry | n/a | No expiry stalls | Wasted refreshes; needs hot-key knowledge |

Stampede defenses: request coalescing (single flight), TTL jitter, stale-while-revalidate, probabilistic early
refresh, locks with short TTL. Eviction: LRU (default), LFU (skewed), FIFO, CLOCK, 2Q and ARC (scan resistant).

## 11. Load balancing algorithms

| Algorithm | Picks | Strengths | Weaknesses |
|---|---|---|---|
| Round robin | Next in rotation | Simple, even for uniform requests | Ignores load and request cost |
| Weighted round robin | Rotation by weight | Heterogeneous capacity | Static weights |
| Random | Uniform random | Stateless, no coordination | Imbalance by chance |
| Power of two choices | Best of 2 random by load | Near-optimal balance, cheap | Needs load signal |
| Least connections | Fewest open connections | Adapts to slow requests | Cold-start flood on new backend |
| Least response time / EWMA | Lowest observed latency | Adapts to degraded nodes | Herding without jitter |
| IP/hash (consistent hashing) | By key hash | Affinity, cache locality | Hot keys; imbalance without vnodes |
| Maglev-style / rendezvous | Hash with minimal disruption | Stable under change | Complexity |

## 12. HTTP status semantics

| Code | Meaning | Retry? |
|---|---|---|
| 200 OK / 201 Created / 202 Accepted / 204 No Content | Success; 202 means accepted for async processing | n/a |
| 301 / 308 | Permanent redirect (308 keeps method) | n/a |
| 302 / 307 | Temporary redirect (307 keeps method) | n/a |
| 304 Not Modified | Conditional GET matched ETag | n/a |
| 400 Bad Request | Malformed request | No |
| 401 Unauthorized | Not authenticated (despite the name) | After re-auth |
| 403 Forbidden | Authenticated but not allowed | No |
| 404 Not Found | No such resource | No |
| 408 Request Timeout | Server gave up waiting for request | Yes |
| 409 Conflict | State conflict (version mismatch, duplicate) | After resolving |
| 410 Gone | Permanently removed | No |
| 412 Precondition Failed | If-Match/If-Unmodified-Since failed | After refetch |
| 413 / 414 | Payload / URI too large | No |
| 422 Unprocessable Content | Well-formed but semantically invalid | No |
| 429 Too Many Requests | Rate limited; honor `Retry-After` | Yes, with backoff |
| 500 Internal Server Error | Server bug or unhandled failure | Maybe (idempotent only) |
| 502 Bad Gateway | Proxy got an invalid response from upstream | Yes |
| 503 Service Unavailable | Overloaded or down; may include `Retry-After` | Yes, with backoff and budget |
| 504 Gateway Timeout | Proxy timed out waiting for upstream | Yes if idempotent (the upstream may still be working) |

Idempotent methods: GET, HEAD, PUT, DELETE, OPTIONS. Safe (read-only): GET, HEAD, OPTIONS. POST and PATCH are
not idempotent by definition: use idempotency keys.

## 13. Common port numbers

| Port | Service | Port | Service |
|---|---|---|---|
| 22 | SSH | 5672 | AMQP (RabbitMQ) |
| 25 / 587 | SMTP / submission | 15672 | RabbitMQ management |
| 53 | DNS (UDP and TCP) | 6379 | Redis |
| 80 | HTTP | 7001-7006 | Redis Cluster (this repo's stack) |
| 123 | NTP (UDP) | 8080 / 8443 | Alternate HTTP / HTTPS |
| 443 | HTTPS (and HTTP/3 over UDP) | 8123 | ClickHouse HTTP |
| 2181 | ZooKeeper | 9000 | MinIO (this repo's stack), ClickHouse native |
| 2379 / 2380 | etcd client / peer | 9042 | Cassandra CQL |
| 3000 | Grafana | 9090 | Prometheus |
| 3306 | MySQL | 9092 | Kafka / Redpanda |
| 4317 / 4318 | OpenTelemetry OTLP gRPC / HTTP | 9200 | Elasticsearch |
| 5432 | PostgreSQL | 11211 | Memcached |
| 6432 | PgBouncer | 16686 | Jaeger UI |
| 27017 | MongoDB | 26379 | Redis Sentinel |

This repo's fixed lab ports are listed in `infra/README.md`.

## 14. Capacity rules of thumb

* **Utilization targets:** keep sustained peak utilization at 50-70% for latency-sensitive services (the
  hockey stick begins around 70-80%). Batch workers can run at 85-95%.
* **N+1 / N+2:** provision so that the loss of one (or two) units still leaves peak load below target.
  With N equal zones, surviving the loss of one needs per-zone peak utilization at most `(N-1)/N` of the
  target: three zones imply running at no more than about 67% of the per-zone limit at peak.
* **Headroom for growth and spikes:** plan for 2x peak surprises and 6-12 months of growth in the
  provisioned capacity; autoscaling reaction time (minutes) is longer than most spikes.
* **Connection pools:** pool size per app instance x instances must stay below the database's connection
  limit. Postgres: a few hundred active connections is a lot; use a pooler. Rule of thumb for a DB pool:
  about `2 x cores + effective spindles` per database server, or derive from Little's law.
* **Thread/concurrency sizing:** concurrency = throughput x latency (Little). 5,000 req/s at 40 ms means
  ~200 in flight.
* **Timeouts:** each hop's timeout must be less than its caller's; budget from the outside in. Typical:
  client 2-5 s, service-to-service 100 ms-1 s, p99 + margin of the dependency.
* **Retries:** at most 2-3 attempts, exponential backoff with full jitter, retry budget about 10% of traffic,
  idempotent operations only (or idempotency keys). Retry at one layer only.
* **Cache sizing:** with Zipf-like access, a cache holding the hottest 1-10% of keys often serves 80-95% of
  reads. Measure the hit-ratio curve (`sdm sim cache --sweep`) instead of guessing.
* **Replication lag budget:** assume it can spike from milliseconds to seconds or minutes under write bursts
  or long-running queries; design reads that need freshness to go to the primary.
* **Shard count:** start with more logical shards than nodes (for example 64-256) so rebalancing moves whole
  shards instead of resplitting.
* **Storage:** plan for 2-3x raw data for replication, plus 20-50% headroom for compaction/vacuum, indexes
  and snapshots; disks above ~80% full cause trouble in LSM and copy-on-write systems.
* **Back-of-envelope rounding:** round to one significant figure, keep units on every line, and state the
  assumption behind every number. An answer within 3x is good; within 10x is acceptable for ruling designs in or out.

## 15. The design-interview skeleton (module 00)

1. Clarify requirements: functional, non-functional (scale, latency, availability, consistency, durability), out of scope.
2. Estimate: users, QPS (average, peak), storage, bandwidth, read/write ratio.
3. API: endpoints, request/response, pagination, idempotency, errors.
4. Data model: entities, keys, access patterns, ERD, store choice.
5. High-level architecture: components and data flow for the main use cases.
6. Deep dives: the 2-3 hardest parts (hot keys, fan-out, consistency, ordering).
7. Failure analysis: what fails, blast radius, detection, mitigation.
8. Scale and evolve: bottlenecks at 10x, observability, rollout, cost.
9. Trade-offs: say what you chose, what you gave up, and what would change your mind.
