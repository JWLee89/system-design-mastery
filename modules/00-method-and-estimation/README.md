# Module 00: How to do system design: the method and estimation

> Time: 7 days at 1.5-3 h/day. Prerequisites: you can read SQL, HTTP and shell, and you have built at least one
> networked service in some language. Output of the module: a measured latency table for your own machine, a
> calibrated estimation toolkit, and a complete design document for a product you choose.

## 1. Why this matters

Most expensive architecture mistakes are made in the first hour, before any code exists, and they are made by
skipping arithmetic. Three recurring shapes:

1. **Over-building.** A team designs a sharded, multi-region, event-sourced system for a workload that peaks at 40
   writes per second and 3 TB of data in five years. One well-provisioned PostgreSQL primary with a replica
   handles that with margin. The cost is not the cloud bill; it is a year of operational complexity the product never needed.
2. **Under-building.** A team ships a single-node design for a launch they believe will be "big", never computes the
   peak, and discovers at 20x average traffic that the connection pool, not the CPU, is the bottleneck.
3. **Building the wrong thing precisely.** Requirements were never written down. "Fast" was never converted to
   "p99 under 200 ms at 5,000 requests/s". The design is internally consistent and answers a question nobody asked.

Method plus estimation is the cheapest defense. A back-of-envelope calculation takes ten minutes and routinely
eliminates two of the five candidate architectures, because the numbers show the problem is either trivially
small (so choose the boring option) or so large that a specific component must be redesigned (so spend your effort
there). Estimation is not about being right to two digits. It is about being right to within a factor of 3, which
is the difference between "one box", "a dozen boxes" and "a data-center-scale problem".

What goes wrong without a repeatable method:

| Symptom | Root cause | Method step that prevents it |
|---|---|---|
| Design review turns into a taste argument | No shared requirements or success metrics | Requirements and SLOs first |
| "We need Kafka" decided in week one | Solution chosen before the load was computed | Estimation before architecture |
| Outage on the first marketing spike | Average used where peak mattered | Peak factors, headroom |
| A 6-month migration nobody can justify | Decisions undocumented, no record of the alternatives | ADRs and a trade-off section |
| Every failure is a surprise | Happy path only | Explicit failure analysis |
| Redesign at 10x growth | No stated evolution path | Capacity plan with triggers |

## 2. Mental model: design is a loop that converges, and numbers are the steering wheel

System design is not a linear checklist you walk once. It is a loop: each step produces constraints that
invalidate earlier guesses. The estimation tells you which parts are hard; the hard parts get the deep dives; the
deep dives expose failure modes; the failure modes change the requirements ("we need a degraded mode").

```mermaid
flowchart TD
    A[1. Clarify: functional + non-functional + scale + constraints] --> B[2. Estimate: QPS, storage, bandwidth, memory, cost]
    B --> C[3. Define API and core entities]
    C --> D[4. Data model and access patterns]
    D --> E[5. High-level design: boxes, arrows, one request path]
    E --> F[6. Deep dives on the 1-3 hardest parts]
    F --> G[7. Failure analysis: what breaks, how it presents, what degrades]
    G --> H[8. Trade-offs recorded: what we rejected and why]
    H --> I[9. Evolution: what changes at 10x, and the trigger metric]
    G -. new requirement, e.g. degraded mode .-> A
    F -. numbers were wrong .-> B
    E -. API awkward .-> C
```

Two analogies worth keeping:

* **Structural engineering.** A bridge engineer does not pick materials and then check load; they compute loads, add
  safety factors, then choose. Peak factor and headroom are your safety factors.
* **Plumbing.** Every pipeline has one narrowest pipe. Estimation finds it. Throughput of the whole system equals
  throughput of its bottleneck, and the interesting engineering is almost always at the bottleneck or at the
  junctions where flows split and merge.

### The unit of thought: a request path with a latency and a failure budget

Whatever the product, learn to describe one request end to end with a time budget per hop. For a read that must
finish in 200 ms at p99:

```mermaid
sequenceDiagram
    participant C as Client
    participant E as Edge / CDN
    participant L as Load balancer
    participant A as App server
    participant K as Cache
    participant D as Database
    C->>E: TLS + HTTP (RTT 20-100 ms WAN)
    E->>L: miss, forward (0.5-1 ms in-region)
    L->>A: pick backend (< 1 ms)
    A->>K: GET key (0.2-1 ms)
    K-->>A: miss
    A->>D: indexed read (1-5 ms; 0.1 ms if hot in memory)
    D-->>A: row
    A-->>C: render + serialize (1-10 ms)
```

Sum the hops. If the WAN round trip is already 80 ms and TLS setup adds two more round trips on a cold connection,
a 200 ms p99 target leaves roughly 40 ms for everything you control. That single observation shapes the
design more than any box-and-arrow aesthetic.

## 3. A repeatable framework, in detail

Use these nine steps for an interview, a design doc, or a hallway conversation. Only the depth changes. For a
45-minute interview, budget roughly: clarify 5 min, estimate 5, API and data model 8, high-level 8, deep dives 12,
failure and trade-offs 7. For a real design doc, the same steps expand into pages and take days.

### Step 1: Clarify requirements

Four categories, written down, each as a testable statement.

**Functional requirements** are verbs the system performs: "a user can shorten a URL", "a user can see posts
from accounts they follow, newest first". Write them as user-visible capabilities, and just as importantly write
the **non-goals**: "no analytics dashboard in v1", "no edit of a posted message". Non-goals are how you stop scope
creep during review.

**Non-functional requirements (NFRs)** are the qualities that constrain the architecture:

| NFR | Question to ask | Example quantified form |
|---|---|---|
| Latency | Which operations, measured where, which percentile? | Redirect p99 < 50 ms server-side |
| Throughput | Average and peak, reads and writes separately | 12k reads/s peak, 120 writes/s peak |
| Availability | Which operations, over what window, what counts as "down"? | 99.95% of redirect requests succeed per 30 days |
| Durability | What may be lost, ever? | No acknowledged payment is ever lost; a lost click event is acceptable |
| Consistency | What may a reader observe? | A user sees their own writes immediately; others within 5 s |
| Freshness | How stale may derived data be? | Search index within 60 s of write |
| Scalability | Growth rate, and what must not need a redesign | 10x users in 18 months without rewrite |
| Security / compliance | Data classification, residency, retention | PII in EU region only; delete within 30 days of request |
| Operability | Who runs it, on-call, deploy cadence | 2 engineers, deploy daily, rollback in 5 min |
| Cost | Budget ceiling or unit economics | Under $0.002 per 1,000 requests |

**Scale** is the set of input numbers for the estimation: users, daily active users (DAU), actions per user per day,
object sizes, growth, geographic distribution, read/write ratio.

**Constraints** are things not up for debate: existing cloud, team skills, compliance, budget, launch date, systems
you must integrate with. A design that ignores constraints is a hobby project. Real designs are mostly
shaped by constraints, which is the largest difference from interview settings (section 9).

Technique: if you cannot get an answer, **state an assumption explicitly and label it**. "Assuming 50M DAU
(assumption A1)". Assumptions are the cheapest thing to fix later because they are enumerated. Hidden assumptions are the ones that
kill you.

### Step 2: Estimate

Covered rigorously in sections 4-6. Output: a table of derived numbers (average and peak QPS per operation, storage
per year and at retention horizon, bandwidth in and out, memory for caches and indexes, rough cost) and, more
importantly, **a one-sentence conclusion** ("writes are tiny; reads dominate; storage is 10 TB so it fits on a
handful of nodes; the hard problem is hot keys").

### Step 3: API and core entities

Define the 3-8 operations that carry the product, with request, response, idempotency and error semantics. Name
the entities and their identifiers. Decisions made here and rarely revisited: ID format (sortable? guessable?
leaks creation rate?), pagination style (offset versus cursor), idempotency keys for mutating calls, versioning
strategy. An API sketch forces you to face read/write asymmetry: "list followers" is a one-liner on a whiteboard and
a 50-million-row query for a celebrity.

### Step 4: Data model and access patterns

List the **queries** before the schema: "get post by id", "get the latest 50 posts by users I follow". The
access patterns choose the store and the keys. A later module on databases covers this in depth; at this stage you decide the
primary store type (relational, key-value, wide-column, document, log), the partition key, and the
strongest consistency needed per entity. Write the ERD, with cardinalities and keys. A schema without access
patterns is decoration.

### Step 5: High-level design

Draw the boxes along one read path and one write path. Keep it to 5-9 components, label each arrow with protocol
and sync or async. Every box must justify itself with a number from step 2 ("cache present because 95% reads and
the database cannot serve 170k reads/s"). If you cannot attach a number to a box, delete it.

### Step 6: Deep dives

Pick the one to three parts where the numbers say it is hard: a hot key, a fan-out, a global uniqueness
constraint, exactly-once effects, a hot partition, a very large object. Go deep: data structures, algorithms,
protocols, failure behavior. A design with five shallow boxes and no deep dive has not been designed.

### Step 7: Failure analysis

For every component and every arrow, ask: what if it is down, slow, wrong, or partitioned from its neighbor? "Slow" is
the most important and the most often skipped. Write for each: detection (which metric), blast radius, mitigation
(timeout, retry with budget, circuit breaker, fallback, shed load), and what the user experiences. Section 8
catalogs failure modes by presentation.

### Step 8: Trade-offs

Record at least the top three decisions in the form: option chosen, options rejected, deciding factor, what would make
us reverse. This is the content of ADRs (section 7).

### Step 9: Evolution

State the scaling path: "At 3x current peak (trigger: primary CPU above 60% at peak for two weeks) add read
replicas; at 10x shard by user_id; the schema keeps user_id in every table to make this possible." Good designs
are not those that scale to infinity but those that **name the next bottleneck and keep the exit open**.

## 4. Back-of-envelope estimation, rigorously

### 4.1 The rules of the game

1. **Work in powers of ten, then refine.** You are after the right order of magnitude, within a factor of 2-3.
2. **Write every assumption and unit.** Units are the checksum: QPS x bytes = bytes/s; users x actions/day / 86,400 = QPS.
3. **Separate average from peak, read from write, hot from cold.**
4. **Sanity-check against a known system** ("Wikipedia serves on the order of thousands of page views per
   second; is my number plausible for my product?").
5. **End with a conclusion that changes the design.** If the result changes nothing, the estimate was not needed
   or was asked at the wrong granularity.

### 4.2 Powers of two and the constants worth memorizing

| Power | Exact | Approx | Name |
|---|---|---|---|
| 2^10 | 1,024 | 10^3 | 1 KiB |
| 2^20 | 1,048,576 | 10^6 | 1 MiB |
| 2^30 | 1,073,741,824 | 10^9 | 1 GiB |
| 2^32 | 4,294,967,296 | 4.3 x 10^9 | IPv4 space; u32 limit |
| 2^40 | 1.0995 x 10^12 | 10^12 | 1 TiB |
| 2^53 | 9.007 x 10^15 | 9 x 10^15 | largest integer exactly representable in an f64 (and in a JavaScript number) |
| 2^63 | 9.22 x 10^18 | 9.2 x 10^18 | i64 max is 2^63 - 1 |
| 2^64 | 1.8 x 10^19 | 1.8 x 10^19 | u64 space |

Time constants:

| Quantity | Value | Round to |
|---|---|---|
| Seconds per day | 86,400 | ~10^5 (a 16% overestimate; fine for 1 digit) |
| Seconds per month (30 d) | 2.59 x 10^6 | ~2.5 x 10^6 |
| Seconds per year | 3.156 x 10^7 | ~3 x 10^7 (pi x 10^7 is a good mnemonic) |

Conversion shortcuts you will use constantly:

* **1M requests per day is about 12 per second** (10^6 / 86,400). 100M/day is about 1,160/s. 1B/day is about 11,600/s.
* **1 request per second sustained is 2.6M requests per month.**
* **1 KB x 1 M objects = 1 GB. 1 KB x 1 B objects = 1 TB.** Memorize: object size in bytes, count in millions gives GB;
  count in billions gives TB.
* **Bandwidth: 1 Gbps is 125 MB/s** raw, about 100-117 MB/s usable payload after protocol overhead. 10 Gbps is 1.25 GB/s.
  Always check bits versus bytes. Network links are in bits, disks and files are in bytes.

### 4.3 The estimation pipeline

```mermaid
flowchart LR
    U[Users: total, DAU, MAU] --> A[Actions per user per day]
    A --> D[Daily operations by type]
    D --> Q[Average QPS = ops/day / 86,400]
    Q --> P[Peak QPS = average x peak factor]
    D --> S[Daily bytes = ops x bytes per op]
    S --> T[Storage = daily bytes x retention x replication x overhead]
    P --> B[Bandwidth = peak QPS x bytes per response]
    P --> N[Servers = peak QPS / per-node capacity / target utilization]
    T --> C[Cost]
    B --> C
    N --> C
```

**Average QPS** = (DAU x actions per user per day) / 86,400.

**Peak QPS** = average QPS x peak factor. The peak factor is the ratio of busiest-second (or busiest-minute) load to
the daily mean. It depends on the product:

| Traffic type | Typical peak/average (approximate, measure your own) |
|---|---|
| Consumer app in a single time zone | 2-4x (evening peak) |
| Globally distributed consumer app | 1.5-2.5x (zones smooth the curve) |
| B2B SaaS, business hours | 3-6x on a 24h average (load is concentrated in 8-10 hours) |
| Event-driven spikes (sales, push notification, live event) | 10-100x for minutes |
| Batch/ETL | Defined by the schedule, not the user curve |

A peak factor of 2-3 over the daily mean is a defensible default for a consumer product. A product with
scheduled pushes ("send notification to 20M users at 9:00") has a **thundering herd** whose peak factor is set by
your own scheduler, and the proper question is "how fast do I want to deliver", not "what is the factor".

**Read/write ratio** drives architecture: 1:1 suggests balanced storage engines; 100:1 or more suggests caching and
read replicas; write-heavy (telemetry, logs, IoT at 1:10 or worse) suggests append-optimized storage (LSM trees, logs)
and batching. State it per entity: tweets might be 1:1000 (read:write) but direct messages 1:1.

**Storage** = items per day x bytes per item x retention days x replication factor x overhead. Overhead is where
naive estimates go wrong. Always add:

* Replication: x3 for typical quorum-replicated stores, x1 plus a standby for a relational primary/replica (x2).
* Index overhead: a secondary index can add 20-100% to a table. In PostgreSQL a heap tuple header is 23 bytes
  (padded to 24) plus a 4-byte line pointer per row, and pages are 8 KiB; B-tree entries add another 16-40 bytes
  per row per index depending on key size. A "100-byte" row is often 150-200 bytes on disk before indexes.
* Compression: columnar stores with typical event data often reach 5-10x; row stores with TOAST/page compression
  commonly 1.5-3x. State which you assume, and **measure** (lab 7 does this).
* Free space and headroom: do not plan to fill disks past 60-70%. Compactions, vacuum, and rebuilds need slack.
  An LSM store can need up to 2x transient space during a major compaction (depends on compaction strategy).
* Backups: another full copy (or more) in object storage, plus the WAL/log retention window.

**Bandwidth** = QPS x bytes per message, separately in and out, at peak. Fan-out multiplies: a write of 1 KB to a chat
room of 1,000 online members is 1 MB of egress per message.

**Memory (cache sizing)**: the working set, not the data set. If access is skewed (Zipf), caching the hottest
10-20% of keys often captures 70-95% of reads, which you can verify using `sdm gen keys` and `sdm sim cache`.
Cache memory = hot keys x (value size + 50-100 bytes of per-entry overhead for typical in-memory hash tables).

**Servers** = peak QPS / (per-node sustainable QPS x target utilization). Use 50-70% target utilization (queueing,
section 5.4), add N+1 or N+2 for failures and deploys, and think in failure domains (can you lose a rack? an
availability zone?). If N=3 nodes and you must survive an AZ loss across 3 AZs, each AZ holding one node, the
remaining 2 nodes must carry 100% of peak, so each runs at up to 50% of peak-capacity. That's the real meaning of
"headroom".

### 4.4 A complete worked example: a URL shortener

Assumptions (all labeled):

* A1: 100M new short URLs per month. A2: read:write = 100:1 (redirects dominate). A3: record = 500 bytes
  (code 7 B, long URL average ~200 B, owner, timestamps, metadata, plus row overhead). A4: retain 5 years.
  A5: peak factor 3. A6: replication 3.

Compute:

* Write QPS average: 100M / 2.59M s = ~39/s. Peak: ~120/s.
* Read QPS average: 3,900/s. Peak: ~11,600/s.
* Records in 5 years: 100M x 60 = 6 x 10^9. Storage: 6 x 10^9 x 500 B = 3 TB; x3 replication = 9 TB; with 1.5x
  index/slack, ~14 TB across the cluster. Per node with 3 shards x 3 replicas: ~1.5 TB each.
* Keyspace: 7 base62 characters give 62^7 = 3.5 x 10^12 codes. After 6 x 10^9 records, 0.17% of the
  space is consumed; random generation collides with probability about n/N = 0.17% per insert at the end, so
  you need a uniqueness check (unique index + retry) but not a coordination service.
* Redirect bandwidth: 11,600/s x ~500 B (headers + 301/302) = ~5.8 MB/s = 46 Mbps. Trivial.
* Cache: if 20% of codes serve 80% of reads and daily active codes are about 1% of all codes at the horizon
  (60M codes), caching 60M x ~300 B = 18 GB would hold the daily working set; even 2 GB likely gives a 70%+
  hit ratio on skewed traffic (to be verified in a lab, not assumed).

Conclusion that changes the design: **writes are only 120/s peak, so a single relational primary is plenty for
write throughput; reads at 11.6k/s peak are served by cache plus replicas; the interesting problems are (a) ID
generation without collisions and without a hot sequence, (b) availability of the redirect path (it must
survive a database failover, so a cache or replicated read path is mandatory), (c) abuse and enumeration.** Notice
that "sharding" appears only in the 10x evolution step, driven by the 14 TB, not by QPS. A design that opens with
"consistent hashing and Kafka" for this workload is miscalibrated.

### 4.5 A second example that goes the other way: fan-out

News feed: 100M DAU, each follows an average of 200 accounts, posts 0.5 times per day, and opens the feed 10 times per day
(read-heavy). Posts per day: 50M, so ~580 post/s average, ~1,700/s peak.

* **Fan-out on write:** each post is written to every follower's feed. Average fan-out 200 gives 580 x 200 = 116,000
  feed inserts per second average, 350k/s peak. Plausible on a sharded store, but a celebrity with 50M followers
  produces 50M inserts from one post, taking minutes even at 100k inserts/s, and the skew breaks averages.
* **Fan-out on read:** each open reads the latest posts from 200 accounts. 100M x 10 = 1B opens per day, 11.6k/s
  average, 35k/s peak, each doing a 200-way merge. Latency is dominated by the slowest of 200 lookups (see section 5.5).

The numbers show that neither pure strategy survives: pure push breaks on celebrities (skewed tail), pure pull
breaks on tail latency. The conclusion is a **hybrid** (push for ordinary accounts, pull-and-merge for celebrities).
That conclusion came from arithmetic before any architecture. A later module on feeds builds it and measures with `sdm gen graph`.

### 4.6 Rust: a calculator that forces you to write down assumptions

Verified with `rustc --edition 2024`. The value is not the code, it is that every input is a named, visible assumption.

```rust
//! Back-of-envelope calculator: inputs are assumptions, outputs are derived.
struct Assumptions {
    dau: f64,               // daily active users
    writes_per_user_day: f64,
    reads_per_user_day: f64,
    bytes_per_write: f64,   // stored bytes per write, before replication
    peak_factor: f64,       // peak QPS / average QPS
    replication: f64,       // copies kept
    retention_days: f64,
}

const SECONDS_PER_DAY: f64 = 86_400.0;

impl Assumptions {
    fn avg_qps(&self, per_user_day: f64) -> f64 {
        self.dau * per_user_day / SECONDS_PER_DAY
    }
    fn peak_qps(&self, per_user_day: f64) -> f64 {
        self.avg_qps(per_user_day) * self.peak_factor
    }
    fn storage_bytes(&self) -> f64 {
        self.dau * self.writes_per_user_day * self.bytes_per_write
            * self.retention_days * self.replication
    }
    fn ingest_bytes_per_sec_peak(&self) -> f64 {
        self.peak_qps(self.writes_per_user_day) * self.bytes_per_write
    }
}

fn human(bytes: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    format!("{v:.1} {}", units[i])
}

fn main() {
    let a = Assumptions {
        dau: 50e6,
        writes_per_user_day: 2.0,
        reads_per_user_day: 100.0,
        bytes_per_write: 1_000.0,
        peak_factor: 3.0,
        replication: 3.0,
        retention_days: 365.0 * 5.0,
    };
    println!("avg write QPS  : {:.0}", a.avg_qps(a.writes_per_user_day));
    println!("peak write QPS : {:.0}", a.peak_qps(a.writes_per_user_day));
    println!("peak read QPS  : {:.0}", a.peak_qps(a.reads_per_user_day));
    println!("5y storage x3  : {}", human(a.storage_bytes()));
    println!("peak ingest    : {}/s", human(a.ingest_bytes_per_sec_peak()));
}
```

Output: avg write QPS 1,157; peak write QPS 3,472; peak read QPS 173,611; 5y storage x3 547.5 TB; peak ingest 3.5 MB/s.
Read that as: **the write rate is tiny but the data volume is large (548 TB)**. Storage and the read path, not write throughput,
are the design drivers. The same inputs, different conclusion than the shortener.

## 5. Latency, throughput, queueing, and tail behavior

### 5.1 Latency numbers every engineer should know

The famous table (Jeff Dean's "numbers everyone should know", popularized by Peter Norvig and others circa 2009-2012)
is a decade old. Orders of magnitude have held; constants have moved. Treat the values below as
**approximate, order-of-magnitude, hardware-dependent** figures for commodity server hardware in the 2020s, and
measure yours.

| Operation | Approx. latency | Mental scale (1 ns = 1 s) |
|---|---|---|
| CPU cycle (3 GHz) | 0.3 ns | |
| L1 cache hit | ~1 ns | 1 s |
| Branch mispredict | ~3-5 ns | |
| L2 cache hit | ~3-5 ns | |
| L3 cache hit | ~10-40 ns | 10-40 s |
| Uncontended mutex lock/unlock | ~15-50 ns | |
| Main memory (DRAM) random read | ~80-120 ns | 1.5-2 min |
| Syscall (trivial, e.g. getppid) | ~100-300 ns (more with mitigations) | |
| Compress 1 KB with a fast codec (Snappy/LZ4) | ~1-3 us | |
| Read 1 MB sequentially from DRAM | ~20-100 us (memory bandwidth 10-50 GB/s per core) | |
| NVMe SSD random 4 KiB read | ~20-100 us (device), 100-200 us with filesystem+queueing | ~day |
| Send 1 KB over a 10 Gbps link (serialization) | ~1 us (+ propagation, stack) | |
| Round trip in the same availability zone | ~100-500 us | |
| Round trip across AZs in a region | ~0.5-2 ms | |
| SATA SSD random read | ~100-500 us | |
| fsync on NVMe (consumer vs enterprise with power-loss protection) | ~50 us - 2 ms | |
| Read 1 MB sequentially from NVMe | ~0.3-1 ms | |
| HDD seek + rotational delay | ~5-10 ms | months |
| Round trip, same continent (e.g. US coast to coast) | ~60-80 ms | |
| Round trip, intercontinental (e.g. Europe to US East) | ~70-100 ms; to Asia/Australia 150-300 ms | |
| TCP connection setup | 1 RTT (SYN, SYN-ACK, ACK) | |
| TLS 1.3 handshake | +1 RTT (TLS 1.2: +2 RTT); 0-RTT resumption possible | |
| DNS lookup (uncached) | ~10-100+ ms | |

Rules of thumb derived from the table, which are what you actually use:

* **Memory is about 1,000x faster than a datacenter network hop, which is about 100-1,000x faster than a cross-continent trip.**
  The consequence: a design with 10 sequential cross-service calls spends more time on the wire than computing.
* **The speed of light in fiber is about 200,000 km/s (roughly 5 us per km one way).** New York to London
  (~5,600 km) has a physical floor of ~28 ms one way, ~56 ms round trip. No engineering removes that; only moving
  data (caches, regions, CDNs) does.
* **Sequential I/O beats random I/O on every medium** by 10-1000x for disk, and by smaller but real margins for SSD and
  DRAM (prefetchers, block granularity). This single fact explains log-structured designs, WAL, and Kafka.
* **A durable write costs an fsync.** Acknowledging a write before it is on stable storage trades durability for
  latency; group commit amortizes the fsync cost over many writes.
* **Handshakes dominate short connections.** A cold HTTPS request from far away can spend 3 RTT before the first
  byte of application data (TCP + TLS 1.2 = 3, TLS 1.3 = 2). Keepalive and connection pooling are first-order optimizations.

### 5.2 How to measure on your machine

Do not trust anyone's table, including this one; build your own. Lab 1 and 2 make you do these. The methods:

| What | How (portable-ish) | Pitfall |
|---|---|---|
| Memory latency at each cache level | Pointer-chase over working sets of 16 KiB ... 512 MiB (snippet below) | Hardware prefetchers defeat sequential access; use a random cyclic permutation. Use an optimized build. |
| Syscall cost | Loop 10^6 times a trivial syscall; time it. `strace -c` on Linux shows counts only. | Library caching (some libc calls avoid the syscall). |
| Disk write and fsync | Append 4 KiB then `fsync`/`fdatasync`, record each (snippet below). Or `dd if=/dev/zero of=f bs=4k count=10000 oflag=dsync` on Linux | Page cache hides the device. On macOS a plain `fsync` does not flush the drive cache; `F_FULLFSYNC` does, and costs far more. Docker volumes on macOS go through a VM and add large overhead. |
| Loopback network RTT | Run `sdm backend --port 9001`, then `sdm load http --url http://127.0.0.1:9001/ --rps 200 --duration 20s --warmup 3s` and read p50 | Loopback has no wire; it measures the stack. Not a network number. |
| Real network RTT | `ping` a host in your region and across regions; `curl -w` timing variables for DNS/connect/TLS/first byte | ICMP can be deprioritized; compare with TCP connect time. |
| Added latency model | Put `sdm proxy` between client and `sdm backend` and POST `latency_ms` to `/faults`; observe that p50 rises by exactly that amount | |
| Generator throughput | `sdm gen users --count 10m --out - | wc -c` with `time`; compute rows/s and MB/s | Pipe consumer may be the bottleneck; also try `--out /dev/null`. |

Memory-latency probe (verified, `rustc --edition 2024 -O`). It builds a random cyclic permutation (Sattolo's
algorithm) so each load depends on the previous one and neither out-of-order execution nor the prefetcher can hide the latency:

```rust
use std::time::Instant;

/// Build a random cyclic permutation (Sattolo) so each load depends on the previous.
fn make_chain(n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x: u64 = 0x9E3779B97F4A7C15;
    let mut next = || { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x };
    for i in (1..n).rev() {
        let j = (next() % i as u64) as usize; // j in [0, i): Sattolo
        v.swap(i, j);
    }
    v
}

fn ns_per_load(bytes: usize) -> f64 {
    let n = bytes / std::mem::size_of::<usize>();
    let chain = make_chain(n);
    let steps = 20_000_000usize;
    let mut p = 0usize;
    let t = Instant::now();
    for _ in 0..steps {
        p = chain[p];
    }
    let el = t.elapsed();
    std::hint::black_box(p);
    el.as_nanos() as f64 / steps as f64
}

fn main() {
    for kib in [16, 256, 4 * 1024, 64 * 1024, 512 * 1024] {
        println!("{:>8} KiB working set: {:>6.1} ns/load", kib, ns_per_load(kib * 1024));
    }
}
```

One run on a laptop printed approximately 1.2 ns (16 KiB, L1), 3.8 ns (256 KiB, L2), 6.5 ns (4 MiB, L2/L3),
110 ns (64 MiB, DRAM) and 130 ns (512 MiB, DRAM plus TLB misses). Your numbers will differ; the **shape** (a staircase
with a roughly 100x jump at the cache boundary) is the point. A staircase is a falsifiable prediction: the
step positions should match your CPU's cache sizes.

Durable-write probe (also verified). It separates the cost of `write` (into the page cache) from the cost of forcing it to the device:

```rust
use std::fs::OpenOptions;
use std::io::Write;
use std::time::Instant;

fn pct(v: &mut Vec<f64>, p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() as f64 - 1.0) * p) as usize]
}

fn main() -> std::io::Result<()> {
    let path = std::env::args().nth(1).unwrap_or("fsync_probe.tmp".into());
    let mut f = OpenOptions::new().create(true).write(true).truncate(true).open(&path)?;
    let buf = [0u8; 4096];
    let (mut w, mut s) = (Vec::new(), Vec::new());
    for _ in 0..2000 {
        let t = Instant::now();
        f.write_all(&buf)?;                       // lands in the page cache
        w.push(t.elapsed().as_secs_f64() * 1e6);
        let t = Instant::now();
        f.sync_data()?;                           // forces the device
        s.push(t.elapsed().as_secs_f64() * 1e6);
    }
    println!("write(4KiB)  p50 {:.1} us  p99 {:.1} us", pct(&mut w, 0.5), pct(&mut w, 0.99));
    println!("sync_data    p50 {:.1} us  p99 {:.1} us", pct(&mut s, 0.5), pct(&mut s, 0.99));
    std::fs::remove_file(path)?;
    Ok(())
}
```

On one laptop this printed write p50 ~80 us and sync_data p50 ~2.8 ms, a ~35x gap. That gap is why a database that
fsyncs every commit tops out at a few hundred to a few thousand commits per second per device, and why group commit
exists: 100 transactions sharing one 2 ms fsync cost 20 us each. (Exact fsync semantics differ by OS and filesystem;
treat the number as that of your machine and path, and never as a universal constant.)

### 5.3 Throughput versus latency, and Little's law

**Latency** is the time for one operation. **Throughput** is operations per unit time. They are linked by
**Little's law**, valid for any stable system regardless of arrival distribution or service discipline:

> L = lambda x W

L is the average number of requests in the system, lambda is the average arrival rate, W is the average time each
spends in the system. Uses:

* A service handling 2,000 req/s with 50 ms mean latency has L = 2,000 x 0.05 = **100 requests in flight on average**.
  If each holds a database connection, you need a pool of well over 100 (peaks, variance) or you will queue.
* Max concurrency lets you bound throughput: with a client concurrency cap of 256 and 100 ms latency, the system
  cannot exceed 256 / 0.1 = **2,560 req/s**, regardless of how fast the server could be. (This is why `sdm load http`
  reports `dropped_client` when the concurrency cap binds.)
* A thread pool of 200 with a 500 ms dependency stall drops throughput to 400 req/s: one slow dependency becomes an
  outage through thread exhaustion.

### 5.4 Queueing: why 80% utilization is not "20% spare"

For a single server with random (Poisson) arrivals and exponential service times (M/M/1), utilization
rho = lambda / mu, mean time in system W = 1 / (mu - lambda) = (1/mu) / (1 - rho). The response time diverges as
rho approaches 1. Verified calculation, mu = 1,000/s (1 ms mean service time):

```rust
/// M/M/1: mean time in system W = 1/(mu - lambda); mean number in system L = rho/(1-rho).
fn main() {
    let mu = 1000.0_f64; // 1 ms mean service time
    for rho in [0.1, 0.5, 0.7, 0.8, 0.9, 0.95, 0.99] {
        let lambda = rho * mu;
        let w_ms = 1000.0 / (mu - lambda);
        let l = rho / (1.0 - rho);
        // Little's law check: L = lambda * W
        let little = lambda * (w_ms / 1000.0);
        println!("rho={rho:.2} W={w_ms:>7.2} ms L={l:>6.2} lambda*W={little:>6.2}");
    }
}
```

| Utilization | Mean time in system | Multiple of service time |
|---|---|---|
| 10% | 1.11 ms | 1.1x |
| 50% | 2.00 ms | 2x |
| 70% | 3.33 ms | 3.3x |
| 80% | 5.00 ms | 5x |
| 90% | 10.0 ms | 10x |
| 95% | 20.0 ms | 20x |
| 99% | 100 ms | 100x |

The hockey stick is why capacity planning targets **50-70%** utilization at peak, and why autoscalers triggering at
85% react too late. Real services are rarely M/M/1: variable service times (a high coefficient of variation, as with
heavy-tailed requests) make the curve steeper (Pollaczek-Khinchine: mean wait scales with (1 + C_s^2)/2), and
multiple servers (M/M/c) with a shared queue flatten it substantially at equal utilization. You will reproduce all of this with
`sdm sim queue` and then with a live `sdm backend` in lab 5.

Percentiles behave worse than means. Under load, p99 grows much faster than the mean because queueing delay is
heavy-tailed: at 90% utilization in M/M/1 the p99 sojourn time is about ln(100) = 4.6 times the mean (the
sojourn time is exponentially distributed with rate mu - lambda), i.e. about 46 ms here versus a 10 ms mean.

### 5.5 Tail latency and fan-out

If a request fans out to N backends in parallel and waits for all, it is slow whenever **any one** is slow. If each
backend is slower than its own p99 with probability 1%, the probability that at least one of N is slow is
1 - 0.99^N:

| Fan-out N | P(at least one backend exceeds its p99) |
|---|---|
| 1 | 1% |
| 10 | 9.6% |
| 100 | 63% |
| 1000 | ~99.996% |

So with fan-out 100, 63% of requests hit at least one backend tail event: the user-visible *median* request is already slower than the per-backend p99.
This analysis is from Dean and Barroso, "The Tail at Scale" (Communications of the ACM, 2013), which also describes
hedged requests and tied requests. Implications for estimation: **never compute end-to-end latency from per-hop
medians**; add per-hop tail behavior and fan-out. Mitigations (later modules on resilience and caching detail them): reduce fan-out, set tight
deadlines, hedge after the p95, drop slow shards and return partial results, cache.

### 5.6 Coordinated omission, in one paragraph

A closed-loop load generator (send, wait for response, send next) slows down when the server slows down, so it stops
sending exactly when the server is struggling and records few slow samples. The reported p99 looks fine while real users, who arrive
on their own schedule, wait in a growing queue. The fix is an **open-loop** generator that schedules requests at a fixed
rate and measures latency from the *intended* send time. This is how `sdm load http` works, and is the reason to
prefer it for every capacity measurement in this curriculum. (The term and the critique are due to Gil Tene.)

## 6. Availability, SLIs, SLOs, SLAs, and cost

### 6.1 Nines to downtime

Allowed downtime = (1 - A) x window. Verified computation (365.25-day year):

```rust
fn downtime_secs(availability: f64, window_secs: f64) -> f64 {
    (1.0 - availability) * window_secs
}

/// Availability of independent components in series (all must work).
fn series(parts: &[f64]) -> f64 {
    parts.iter().product()
}

/// Availability of `n` independent replicas in parallel (any one suffices).
fn parallel(a: f64, n: u32) -> f64 {
    1.0 - (1.0 - a).powi(n as i32)
}

fn main() {
    let year = 365.25 * 86_400.0;
    for a in [0.99, 0.999, 0.9995, 0.9999, 0.99999] {
        let d = downtime_secs(a, year);
        println!("{:>8.3}% -> {:>9.1} min/yr, {:>7.1} min/30d",
            a * 100.0, d / 60.0, downtime_secs(a, 30.0 * 86_400.0) / 60.0);
    }
    // Five 99.9% dependencies in series:
    println!("5 x 99.9% in series = {:.4}", series(&[0.999; 5]));
    // Two 99% replicas in parallel, if failures were independent:
    println!("2 x 99% parallel    = {:.4}", parallel(0.99, 2));
}
```

| Availability | Downtime per year | Per 30 days | Per day |
|---|---|---|---|
| 99% (two nines) | 3.65 days (87.7 h) | 7.2 h | 14.4 min |
| 99.9% (three) | 8.77 h | 43.2 min | 1.44 min |
| 99.95% | 4.38 h | 21.6 min | 43 s |
| 99.99% (four) | 52.6 min | 4.3 min | 8.6 s |
| 99.999% (five) | 5.26 min | 26 s | 0.86 s |

Three facts that matter more than the table:

1. **Series multiplies, so dependencies erode availability.** A request that needs five independent 99.9% dependencies
   is available 0.999^5 = 99.5% (about 44 hours of downtime a year), worse than any one of them. This is why you
   count hard dependencies on the critical path and why fallbacks (serve stale, skip the optional component) are worth more than a
   fifth nine on any component.
2. **Parallel redundancy helps only if failures are independent.** Two 99% replicas give 99.99% *if independent*.
   In practice they share a deployment pipeline, a config push, a region, a bug and a power feed. Correlated
   failure, not independent hardware failure, causes most large outages. Redundancy calculations are upper bounds.
3. **Four nines means 4 minutes per month**, shorter than most human incident-detection plus response. Above roughly
   99.9% you must rely on automated detection and recovery; humans cannot be the recovery mechanism.

### 6.2 SLI, SLO, SLA

* **SLI (service level indicator):** a measured ratio of good events to valid events, from the user's viewpoint. Examples:
  fraction of HTTP requests that return non-5xx within 300 ms; fraction of messages delivered within 2 s; fraction
  of reads returning data no older than 5 s. Good SLIs are ratios in [0, 1] with a clear numerator and denominator.
* **SLO (service level objective):** a target for the SLI over a window: "99.9% of requests are good, measured over a rolling
  30 days". Internal, a decision tool.
* **SLA (service level agreement):** a contract with consequences (credits, penalties), typically **looser** than the
  internal SLO so you have a margin before paying.

The Google SRE book (*Site Reliability Engineering*, Beyer, Jones, Petoff, Murphy, 2016) and *The Site Reliability
Workbook* (2018) are the references. Core mechanisms:

**Error budget** = 1 - SLO. At 99.9% over 30 days the budget is 43.2 minutes of full outage, or equivalently
0.1% of requests failing. The budget turns reliability into an economic decision: while budget remains, ship; when it is exhausted,
prioritize reliability. It resolves the dev-versus-ops argument with a number.

**Burn rate** = observed error ratio / allowed error ratio. A burn rate of 1 consumes exactly the budget by the end
of the window; 14.4 consumes 2% of a 30-day budget in one hour. The SRE Workbook ("Alerting on SLOs") recommends
multi-window, multi-burn-rate alerts: page at 14.4x over 1 hour (2% of budget) and 6x over 6 hours (5%), and open a ticket at
1x over 3 days (10%), each paired with a shorter window to ensure the problem is still happening.

```rust
/// Burn rate = observed error ratio / allowed error ratio (1 - SLO).
fn burn_rate(bad: f64, total: f64, slo: f64) -> f64 {
    (bad / total) / (1.0 - slo)
}
/// Time to exhaust the whole-window budget at a constant burn rate.
fn hours_to_exhaust(window_days: f64, burn: f64) -> f64 {
    window_days * 24.0 / burn
}
fn main() {
    let slo = 0.999;
    let b = burn_rate(144.0, 10_000.0, slo); // 1.44% errors in the window
    println!("burn = {b:.1}x, budget gone in {:.1} h of a 30d window", hours_to_exhaust(30.0, b));
    println!("budget in a 30d window: {:.1} min", (1.0 - slo) * 30.0 * 24.0 * 60.0);
}
```

Output: burn 14.4x, budget gone in 50 hours; 43.2 minutes of budget in 30 days.

**Choosing SLIs well.**

| Rule | Why | Counter-example |
|---|---|---|
| Measure from the user's side (load balancer or client), not the app process | The app cannot see requests that never reached it | App-side success rate 100% while the LB drops half the traffic |
| Use ratios of good/total, not averages | Averages hide tails | Mean latency 40 ms while 3% of users wait 5 s |
| Use percentile *thresholds as events* ("fraction under 300 ms") | Makes latency an SLI with a budget | "p99 < 300 ms" as a single number cannot be aggregated across instances |
| One or two SLIs per user journey | Too many SLIs means none is acted on | 40 dashboards, no pages |
| Cover durability and freshness separately where they matter | Availability can be perfect while data is silently stale or lost | A replica serving 2-hour-old data with 100% "availability" |
| Do not aggregate percentiles across hosts by averaging | Averaged percentiles are meaningless | Average of 10 per-host p99s is not the fleet p99; merge histograms instead |

### 6.3 Functional vs non-functional, and the trade-off space

Functional requirements say what the system does; non-functional requirements say how well. Functional requirements
rarely determine architecture (any store can hold a URL); non-functional ones nearly always do (can it lose
data? serve stale? survive a region?). **Architecture is the set of decisions that make non-functional requirements true.**

The trade-off space has more than the classic corners. Five axes pull against one another:

```mermaid
flowchart TD
    C[Consistency] --- A[Availability]
    A --- L[Latency]
    L --- K[Cost]
    K --- X[Complexity / operability]
    X --- C
    C --- L
    A --- K
    L --- X
```

| You want more of | Typically costs you | Mechanism |
|---|---|---|
| Strong consistency | Latency and availability under partition | Coordination round trips; a quorum or leader must be reachable (CAP; PACELC) |
| Low latency | Consistency or cost | Caches and replicas serve possibly stale data; more memory and more regions cost money |
| Availability | Consistency, cost, complexity | Replicas in more failure domains; conflict handling; failover machinery that itself can fail |
| Durability | Latency, cost | fsync, synchronous replication, cross-region copies |
| Low cost | Latency, availability | Fewer replicas, smaller headroom, cold tiers |
| Simplicity | Every other axis, at some scale | Single node: simplest, strongly consistent, lowest latency, until it is not |

Two notes. First, **CAP** is narrow: during a network partition, a system must choose between consistency (linearizability)
and availability for the affected operations (Gilbert and Lynch, 2002, formalizing Brewer's conjecture). It says nothing about the
no-partition case. **PACELC** (Abadi, 2012) extends it: if Partition, choose A or C; Else, choose Latency or Consistency. In
normal operation, nearly every consistency decision is really a latency decision. Second, **complexity is a first-class cost**, usually
the one underweighted. A design with four stores and two queues has more failure modes, more on-call load and a
longer onboarding time. Choose the simplest design that meets the quantified requirements with headroom; add components
only when a specific number demands it.

### 6.4 Cost thinking

Cost is an NFR and a design input; at scale it often decides between otherwise equivalent designs. Think in unit economics
(cost per 1,000 requests, per active user per month, per GB stored per month) and know the structure of the bill.
Approximate public-cloud price structure (order of magnitude; **check current price pages; they change**):

| Resource | Approx. order of magnitude | Design consequence |
|---|---|---|
| Compute (general vCPU-hour, on-demand) | ~$0.02-0.05 per vCPU-hour | 1 vCPU running a month is ~$15-35; 100 nodes of 16 vCPU is ~$25-55k/month |
| Memory | Bundled with compute; RAM-heavy instances cost proportionally more per GB | Caching 1 TB in RAM costs 10-20x more than 1 TB on SSD |
| Block SSD storage | ~$0.08-0.15 per GB-month | 10 TB replicated x3 is ~$2.4-4.5k/month |
| Object storage | ~$0.02-0.025 per GB-month (standard tier) | 10-100x cheaper than block per GB; cold tiers cheaper still |
| Internet egress | ~$0.05-0.09 per GB | Serving 100 TB/month out is ~$5-9k; a CDN usually lowers it |
| Cross-AZ traffic | ~$0.01 per GB each direction | Chatty replication or microservices across AZs add real money |
| Managed database markup | 1.5-3x raw compute | Buy for operations savings, not for price |

Worked: the shortener's egress is 46 Mbps, about 15 TB/month (46e6/8 x 2.6e6 s = 15 TB at constant peak, so well
below that in reality), costing perhaps a few hundred dollars. The feed's fan-out on write at 116k inserts/s,
1 KB each, is 116 MB/s of internal writes: about 300 TB/month of replicated writes, probably cross-AZ. That is where the bill
(and the disk wear) is. **Estimate cost the same way as load: find the dominant term first.** It is nearly always egress, cross-AZ
traffic, stored bytes with replication and retention, or RAM.

## 7. Design documents, ADRs, and design reviews

### 7.1 Why write

A design doc is a thinking tool first and a communication tool second. Writing exposes unstated assumptions, forces linear
reasoning (diagrams hide gaps; prose does not), creates a review artifact and leaves a record of *why*. Rule of thumb: write a doc
when the cost of being wrong exceeds a week of work, when more than one team is affected, or when the change is hard to reverse.
Skip it for reversible changes you can try in a day.

The skeleton used throughout this curriculum (see `templates/design-doc.md`): Requirements, Estimation, API, Data model,
Architecture, Trade-offs considered, Failure analysis, Capacity plan, Rollout, Open questions. Add at the top: title,
authors, status, reviewers, date, and a 5-line summary. Principles:

* **Lead with the problem and the numbers**, not the solution. A reader should be able to disagree with your assumptions in section 2 before they see your architecture.
* **Alternatives considered is the most valuable section.** A doc with no rejected alternatives is an announcement.
* **Non-goals** limit scope and prevent drift.
* **Open questions** are honest and dated; each has an owner.
* Keep it as short as the change allows; 3-8 pages is typical for a significant design. Link out for detail.

### 7.2 Architecture Decision Records

An ADR (the form popularized by Michael Nygard's 2011 post "Documenting Architecture Decisions") is one short file per decision, immutable once accepted
(supersede, do not edit). Fields:

```markdown
# ADR-0007: Use PostgreSQL as the system of record for short links

- Status: Accepted (supersedes none) | Date: 2026-03-02 | Deciders: A, B
## Context
Writes: 120/s peak. Reads: 11.6k/s peak, 95%+ cacheable. 3 TB at 5 years. Team has strong Postgres experience (constraint).
Need: unique codes, transactional create, point lookups by code, owner listing.
## Options
1. PostgreSQL primary + 2 replicas + Redis cache.
2. DynamoDB-style key-value store.
3. Cassandra-style wide-column cluster.
## Decision
Option 1.
## Consequences
+ Uniqueness via unique index; simple ops; ad hoc queries.
- Single write primary: ceiling ~5-10k writes/s on this schema (to be validated); failover takes 30-60 s (cache must cover).
- Sharding is a future project; user_id/code remain in every table to keep it possible.
## Revisit when
Sustained writes above 2k/s, or storage above 20 TB, or p99 primary CPU above 60% at peak for 14 days.
```

Note the **"Revisit when"** line: a decision with a trigger metric is a plan; one without is a dogma.

### 7.3 Giving and receiving a design review

**As author:** circulate early, ask specific questions ("I am least sure about the failover story"), bring the numbers, bring the
alternatives you rejected, and separate "I disagree" from "this will break". Treat review comments as bug reports on the design.

**As reviewer:** read in this order.

1. **Requirements and non-goals.** Are they right? Is something missing (compliance, data deletion, multi-tenancy)?
2. **Estimation.** Re-derive two numbers independently. Wrong assumptions are the highest-leverage find.
3. **Data model and invariants.** What must always be true? Where is it enforced? What if two writers race?
4. **The write path and its failure semantics.** Where is the commit point? What happens on retry? What is duplicated?
5. **Failure analysis.** Pick three components at random and ask "slow, not down". Look for unbounded queues, retries without budgets,
   missing timeouts, shared fate.
6. **Operability.** How do we deploy, roll back, migrate, observe? What alert wakes someone, and what do they do?
7. **Evolution.** What is the next bottleneck, and is the exit open?

Good review comments are specific, quantified, and propose a test: "At peak 3.5k writes/s with 3 index updates each, the
primary does ~14k index writes/s; have we measured that on a representative instance?" Bad comments are taste ("I prefer
Go"), vague ("won't scale"), or scope-shifting ("but what about an AI recommendation engine?"). Rate each comment as
blocking, strong suggestion, or nit. Review the design, not the person.

## 8. Failure modes of the *process* and of estimates

How wrong estimates present, and the mitigation:

| Failure | Presentation | Root cause | Mitigation |
|---|---|---|---|
| Average-not-peak | Fine in tests, falls over at the marketing spike | Used daily mean | Peak factor; load test at 3x peak with `--rps-profile` ramps |
| Ignoring skew | One shard or key at 100% CPU, others idle | Assumed uniform load | Model Zipf; compute hottest-key rate; `sdm sim shard --dist zipf:...` |
| Forgetting overhead | Disk full at 55% of the predicted date | Ignored index, replication, MVCC bloat, free-space | Measure bytes/row on real data; add 1.5-2x |
| Per-hop medians summed | p99 miss despite every hop "fast" | Ignored tail and fan-out | Budget by percentile; compute fan-out tail |
| Unit slip | Off by 8x | Bits vs bytes, KB vs KiB, per-day vs per-second | Write units in every line |
| Wrong growth model | Design obsolete in 6 months | Linear assumption for exponential product | State growth rate, review quarterly |
| Compounding conservatism | Cost 20x what is needed | Every factor padded 2x | Pad once, at the end; show central and worst-case |
| Anchoring on a favorite technology | Estimation backfilled to justify | Decision before numbers | Write the estimate before naming components |
| Unvalidated per-node capacity | "A node does 50k QPS" (it does 4k on your schema) | Vendor benchmark | Measure on your schema and hardware before using the number |

The correct handling of uncertainty: give a **range** ("peak reads 8-20k/s; design for 20k, alert at 12k") and identify which assumption
dominates the range. The sensitivity analysis (what if peak factor is 6 not 3?) is worth more than a third significant digit.

## 9. Interview versus real world

| Dimension | Interview | Real project |
|---|---|---|
| Requirements | Interviewer supplies and you elicit | Ambiguous, political, changing; elicited from product, legal, support, data |
| Constraints | Few, stated | Many, hidden: existing systems, team skill, budget, compliance, vendor contracts |
| Scale | Hypothetical (often inflated) | Measurable from production (logs, metrics); real growth curves |
| Time | 45 min | Days to weeks; iteration with prototypes and load tests |
| Greenfield | Usually | Rarely; migration and coexistence dominate |
| Evaluation | Breadth, reasoning, communication | Whether it ships, runs, and survives; operational cost over years |
| Best answer | Shows the framework, trade-offs, depth in 1-2 areas | The most boring design meeting the NFRs, with a clear evolution path |
| Estimation | Order of magnitude, quickly | Validated against measurements and load tests; revisited |
| Failure analysis | A discussion | Game days, runbooks, chaos experiments |
| People | Single decision-maker | Consensus, buy-in, on-call ownership, hiring |

What transfers: the framework, estimation, trade-off vocabulary and the habit of naming the bottleneck. What does not: the
tendency to reach for the most impressive architecture. In an interview, show breadth then depth and explicitly
say what you would measure. In the real world, **the senior move is usually to remove a component**. Interview traps are listed in section 12.

## 10. Real-world references (only ones I am certain of)

* **Dean, J., "Designing Lessons and Advice from Building Large Distributed Systems"** (LADIS 2009 keynote): the best-known source of the
  "numbers everyone should know" slide.
* **Dean, J. and Barroso, L. A., "The Tail at Scale", CACM 56(2), 2013**: the fan-out tail analysis above; hedged and tied requests.
* **Beyer et al., *Site Reliability Engineering* (O'Reilly, 2016)** and ***The Site Reliability Workbook* (2018)**: SLIs, SLOs, error budgets and
  burn-rate alerting. The workbook chapter "Implementing SLOs" and "Alerting on SLOs" give the numeric examples cited here.
* **Gilbert, S. and Lynch, N., "Brewer's conjecture and the feasibility of consistent, available, partition-tolerant web services" (2002)** and
  **Abadi, D., "Consistency Tradeoffs in Modern Distributed Database System Design" (IEEE Computer, 2012)** for CAP and PACELC.
* **Nygard, M., "Documenting Architecture Decisions" (2011)**: the ADR form.
* **Little, J. D. C., "A Proof for the Queuing Formula: L = lambda W" (Operations Research, 1961)**.
* **Gil Tene, "How NOT to Measure Latency"** (conference talk): coordinated omission.
* **Kleppmann, M., *Designing Data-Intensive Applications* (2017)**, chapter 1 on reliability, scalability, maintainability, including the
  discussion of percentiles and fan-out tail amplification.

## 11. Day-by-day plan (7 days, 1.5-3 h per day)

Companion files, written separately: `labs.md` (Labs 1-8), `project.md`, `drills.md`, `review.md`. The lab numbering below is the intended
numbering; if your `labs.md` differs, follow the topic.

| Day | Focus | Do | Done when |
|---|---|---|---|
| 1 | Framework and requirements | Read sections 1-3. In `drills.md`, do the requirement-clarification drills (turn 5 vague asks into quantified NFRs). Skim `templates/design-doc.md`. | You can recite the nine steps and write an NFR table for a product in 10 minutes |
| 2 | Estimation toolkit | Read section 4. Memorize the constants. Do the pencil drills in `drills.md` (QPS, storage, bandwidth). Compile the calculator from 4.6 and change the assumptions to the shortener. | You reproduce the shortener and feed numbers from a blank page within 10% |
| 3 | Measure your machine (Labs 1-3) | Lab 1: memory and syscall latency. Lab 2: disk write and fsync, page cache versus device. Lab 3: network RTT: loopback vs `sdm proxy` with injected latency vs real `ping`. Fill your own copy of the latency table. | A table of measured values with ranges, and one number that surprised you |
| 4 | Throughput, queueing, tails (Labs 4-5) | Read section 5. Lab 4: `sdm gen` throughput for each generator, rows/s and MB/s. Lab 5: drive `sdm backend` at 30%, 60%, 80%, 95% of its capacity with `sdm load http`; compare with `sdm sim queue` and the M/M/1 table. | Measured p99 vs utilization curve overlays the simulation within a factor of 2; you can explain any gap |
| 5 | Storage estimation with real data (Labs 6-7) | Lab 6: generate 1M, 10M and 100M users (`sdm gen users`), compute bytes/row of the CSV. Lab 7: load into PostgreSQL (`infra/compose/postgres.yml`), compare `pg_total_relation_size` against your estimate; add indexes and measure again. | Estimate within 30% of measured; you know your per-row overhead and index multiplier |
| 6 | SLOs, availability, cost (Lab 8) and design docs | Read sections 6-7. Lab 8: define an SLO for `sdm backend`, drive load while toggling `error_rate`, and compute burn rate and time to exhaustion. Start `project.md`: choose a product, write sections 1-3 (requirements, estimation, API). | An SLO, measured burn rate, and the first half of the design doc |
| 7 | Project completion and review | Finish `project.md`: data model, architecture, trade-offs, failure analysis, capacity plan, evolution. Write two ADRs. Swap with a peer or self-review using section 7.3. Then do `review.md`. | A complete design doc, two ADRs, self-review scored with the rubric |

If time is short, protect Days 3, 5 and the project. Measuring beats reading.

### Project preview: five products, pick one

`project.md` asks for a full estimation and design document for one of these. Each is chosen so that the estimate points to a different dominant problem
(and each has a matching `sdm gen trace --kind ...` generator):

| Product | Trace kind | What the numbers will probably show | Where the design effort goes |
|---|---|---|---|
| URL shortener | `shortener` | Tiny writes, read-heavy, small data | ID generation, cache hit ratio, redirect availability |
| News feed | `feed` | Moderate writes, huge fan-out, skewed follow graph | Push versus pull hybrid, celebrity handling, tail latency |
| Product catalog / e-commerce | `catalog` | Read-heavy, search and browse, inventory contention | Cache invalidation, search, stock consistency at checkout |
| Chat | `chat` | Many small messages, long-lived connections, per-room ordering | Connection fan-out, ordering, offline delivery, storage growth |
| Payments | `payments` | Low QPS, extreme correctness requirements | Idempotency, durability, double-entry ledger, reconciliation |

Whichever you choose, fill the design-doc template section by section and make every box on your architecture diagram cite a number from your estimation section.

## 12. Anti-patterns and interview traps

* **Starting with technology names.** "We'll use Kafka, Cassandra and Kubernetes" before a single number. Fix: write the estimate and NFRs first; name
  components only when a number demands them.
* **Skipping clarification.** Spending 40 minutes on a design for the wrong problem. Fix: five minutes of questions; write assumptions on the board.
* **False precision.** "We need 3,472.2 QPS" from numbers accurate to a factor of 2. Fix: round; report ranges.
* **Estimating with averages only.** Fix: always compute peak, and find the burst source.
* **The silver-bullet cache.** "Add Redis" with no hit-ratio estimate, invalidation plan or cold-start analysis. A cache miss storm after restart
  can take down the database it protects. Fix: estimate hit ratio, size the database for the miss rate with a cold cache.
* **Premature distribution.** Sharding at 200 GB; microservices for a team of four. Fix: scale up first when numbers allow; each boundary costs latency, consistency and operational load.
* **Ignoring the data model.** Boxes and arrows with no schema or access patterns. Fix: queries first.
* **Happy-path-only design.** No timeouts, no retry budgets, no overload behavior. Fix: for each arrow answer "slow, down, wrong".
* **Quoting CAP as an argument-ender.** "It's AP so eventual consistency" without saying what anomalies users will see, or how long it lasts.
* **Treating "five nines" as free.** Nobody can build five nines out of components in series on a single region without enormous investment. Fix: state the realistic target and the budget in minutes.
* **Unmeasured claims.** "Postgres does 50k QPS". On what hardware, schema, and access pattern? Fix: measure, or label as a hypothesis to validate.
* **Over-padding.** Multiplying every number by 2 "to be safe" compounds into a 30x overbuild. Pad once.
* **Not stating what you would change at 10x.** The interviewer, and your future self, want the exit path.
* **Drawing without flow.** An architecture diagram with no request path traced through it. Fix: trace one read and one write, with latency and failure at each hop.

## 13. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapters 1-2 for the vocabulary used throughout.
* Betsy Beyer et al., *Site Reliability Engineering* (2016): chapters on SLOs, monitoring, and "Embracing Risk".
* Betsy Beyer et al., *The Site Reliability Workbook* (2018): "Implementing SLOs", "Alerting on SLOs".
* Neil Gunther, *Guerrilla Capacity Planning* (Springer, 2007): the universal scalability law and queueing for practitioners.
* John Allspaw, *The Art of Capacity Planning* (O'Reilly, 2008; a 2nd edition appeared in 2017): a practical measurement-first approach.
* Raj Jain, *The Art of Computer Systems Performance Analysis* (Wiley, 1991): measurement methodology and queueing basics.
* Brendan Gregg, *Systems Performance: Enterprise and the Cloud* (Pearson, 2nd ed. 2020): USE method, latency measurement.
* Jeff Dean and Luiz Andre Barroso, "The Tail at Scale" (CACM, 2013).
* Michael Nygard, *Release It!* (Pragmatic Bookshelf, 2nd ed. 2018): the failure-mode catalog you will lean on from the resilience modules onward.
* Andrew Tanenbaum and Maarten van Steen, *Distributed Systems* (3rd ed., 2017): for background on models and terminology.
