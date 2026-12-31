# Module 05: Scaling databases: replication, sharding, consistency, NoSQL

Estimated time: 7 days at 1.5-3 hours per day. Prerequisites: a working model of one relational database (indexes, transactions, WAL), and the capacity-estimation habits from the earlier modules. Companion files (written separately): `labs.md`, `project.md`, `drills.md`, `review.md`.

## 1. Why this matters: what breaks without it

A single well-tuned Postgres or MySQL node on modern hardware is a remarkably strong baseline. As rough, hardware-dependent orders of magnitude: tens of thousands of simple indexed point reads per second per node, thousands to low tens of thousands of small committed write transactions per second (bounded mainly by commit fsync and WAL bandwidth), and working sets of a few TB before backup, restore and vacuum times become operational problems. Measure your own with `pgbench`; do not trust any number in this module without doing so.

You leave that regime for one of five reasons: read QPS beyond one node (cache, indexes, then replicas); write throughput beyond one node's WAL/fsync or lock capacity (batching, schema fixes, bigger node, then sharding); a dataset whose backup, restore or vacuum time exceeds the RTO (archival, partitioning, then sharding); availability (replication plus failover); and multi-region latency (regional replicas, then multi-leader or geo-partitioned NewSQL).

What goes wrong in production when teams skip the fundamentals in this module:

* A read replica is added, users complain that "my post vanished after I saved it", and nobody can reproduce it because it only happens when replica lag exceeds the redirect latency.
* A failover "works" in the demo, then a network partition makes the old primary keep accepting writes while the new one does too. Two diverged histories exist and one must be thrown away. GitHub's public post-incident analysis of 21 October 2018 describes this class of event: a roughly 43-second network partition between a primary data center and the rest of the topology led an automated tool to promote primaries in another region, and restoring consistent data took on the order of a day.
* Sharding by `hash(id) mod N` is chosen, then adding a node remaps about 80% of keys (for N=4 to 5), turning a capacity addition into a full data migration.
* A shard key that looks even (user id) hides a single celebrity or tenant that is 40% of traffic, and one shard sits at 95% CPU while seven idle.
* A team picks a NoSQL store for "scale" and discovers that their ad-hoc reporting queries, secondary lookups and multi-row invariants each now require an application-level reimplementation.

The principle underlying the whole module: **scaling a database means giving up some combination of single-copy semantics, cheap transactions, and ad-hoc queries.** The skill is to give up the minimum, knowingly, and to be able to say which guarantee each user-facing operation actually needs.

## 2. Mental model

Three orthogonal axes. Most confusion comes from conflating them.

```mermaid
flowchart LR
    subgraph Replication["Replication: same data, many copies"]
      direction TB
      R1[Goal: availability, read scale, locality]
      R2[Cost: lag, divergence, failover complexity]
    end
    subgraph Partitioning["Partitioning (sharding): different data, many nodes"]
      direction TB
      P1[Goal: write scale, storage scale]
      P2[Cost: cross-shard queries and transactions, resharding]
    end
    subgraph Consistency["Consistency model: what readers may observe"]
      direction TB
      C1[Goal: a contract the application can reason about]
      C2[Cost: latency and availability]
    end
    Replication --- Consistency
    Partitioning --- Consistency
```

* **Replication** copies the same data to several nodes. It scales reads and buys availability. It does not scale writes (every replica applies every write) and does not scale storage.
* **Partitioning** splits the data so each node owns a subset. It scales writes and storage. It does not by itself provide availability; each partition is typically also replicated.
* **Consistency model** is the contract between the system and the client about which histories are observable. It is the price list for the first two.

A real production system is a grid: N shards, each a replica group of R nodes. Vitess, Citus, Redis Cluster, Cassandra, DynamoDB, MongoDB sharded clusters, Spanner and CockroachDB are all instances of this grid with different choices in each cell.

## 3. Vertical vs horizontal scaling

Vertical scaling needs no application changes, keeps full transactions and joins, and is minutes of work, but has a ceiling (large cloud instances reach multiple TB RAM and hundreds of vCPUs, with superlinear cost at the top) and a whole-system blast radius. Horizontal scaling has no practical ceiling and can isolate failures per shard, but costs routing, lag handling, restricted transactions and joins, per-shard backups and migrations, and weeks to quarters of work.

Rule: scale vertically until the cost curve, the failure blast radius, or a hard limit forces you out, and do the schema, index and query work first. The expensive part of horizontal scaling is not the sharding code; it is the permanent loss of cross-entity transactions and queries. Sharding is a one-way door: undoing it means a second migration.

Back-of-envelope: a node with group commit sustains roughly 5,000-30,000 commits/s (cloud network disks at the low end because fsync is about 1-2 ms; local NVMe about 0.1 ms). If your peak is 3,000 commits/s and growing 2x a year, spend the time on batching, not sharding.

## 4. Replication

### 4.1 Topologies

```mermaid
flowchart TB
    subgraph SL[Single-leader]
      L1[(Leader)] --> F1[(Follower)]
      L1 --> F2[(Follower)]
      F1 --> F3[(Cascading follower)]
    end
    subgraph ML[Multi-leader]
      A[(Leader A, region 1)] <--> B[(Leader B, region 2)]
      B <--> C[(Leader C, region 3)]
      A <--> C
    end
    subgraph LL[Leaderless]
      N1[(Node 1)]
      N2[(Node 2)]
      N3[(Node 3)]
      Cl[Client] --> N1
      Cl --> N2
      Cl --> N3
    end
```

| Topology | Writes accepted at | Conflicts | Typical systems | Choose when |
|---|---|---|---|---|
| Single-leader | One node | Impossible by construction | Postgres, MySQL, MongoDB replica sets, Redis with replicas, SQL Server AGs | Default. Almost always. |
| Multi-leader | Any leader | Yes, must be resolved | MySQL group/circular setups, CouchDB, collaborative editors, per-datacenter leaders | Multi-region writes with local latency; offline clients |
| Leaderless | Any node, via quorum | Yes, resolved on read or by LWW | Dynamo, Cassandra, Riak, Voldemort | Very high availability requirements, tolerance for convergence semantics |

### 4.2 What actually gets shipped

| Mechanism | What is sent | Strengths | Weaknesses |
|---|---|---|---|
| Statement-based (old MySQL default) | The SQL text | Compact | Non-deterministic functions (`NOW()`, `RAND()`, `UUID()`), auto-increment ordering, triggers and side effects diverge replicas |
| Physical / WAL shipping (Postgres streaming replication) | Byte-level page changes from the write-ahead log | Exact copy, simple, fast, supports `hot_standby` reads | Same major version and architecture; whole cluster only; cannot filter tables; the replica replays WAL in a single process, so a write-heavy primary can outrun replay |
| Logical row-based (MySQL `binlog_format=ROW`, Postgres logical replication since 10) | Row changes: which row, before/after images | Cross-version, selective (publications), usable for CDC and online migration, decouples from storage format | Larger volume for bulk updates; DDL and sequences need care; replication slots retain WAL and can fill the primary disk if a consumer stalls |

Modern MySQL uses row-based (or mixed) logging with GTIDs (global transaction identifiers) so replicas can be repositioned by transaction id rather than binlog file and offset. Postgres tracks position as an LSN (log sequence number), a byte offset into the WAL; `pg_current_wal_lsn()` on the primary and `pg_last_wal_replay_lsn()` on a replica let you compute lag in bytes, and `pg_stat_replication` exposes `write_lag`, `flush_lag` and `replay_lag` as time intervals.

### 4.3 Synchronous, asynchronous, semi-synchronous

The question is when the leader acknowledges the client's commit relative to the follower's state.

```mermaid
sequenceDiagram
    participant C as Client
    participant L as Leader
    participant F as Follower
    C->>L: COMMIT
    L->>L: write WAL, fsync (local durability)
    L-->>F: stream WAL record
    alt asynchronous
        L-->>C: ack (follower may not have it)
    else synchronous
        F->>F: write / fsync / apply
        F-->>L: ack
        L-->>C: ack (follower has it)
    end
```

Postgres exposes this per transaction through `synchronous_commit`: `off` (ack before local fsync: bounded loss on crash, no corruption), `local` (local fsync only), `remote_write` (standby has received and handed to the OS), `on` (standby has fsynced; default when sync standbys are configured), `remote_apply` (standby has replayed, so reads on that standby see the write). `synchronous_standby_names` supports `FIRST n (a,b,c)` (priority-based) and `ANY n (a,b,c)` (quorum). MySQL offers semi-synchronous replication: the primary waits for at least one replica to acknowledge receipt (relay log written), not application, with a timeout after which it silently degrades to async. That degradation is a design choice you must know about when someone claims "we have zero data loss".

| Mode | Commit latency added | Durability on leader loss | Availability when a follower dies |
|---|---|---|---|
| Async | 0 | Can lose the unreplicated tail (RPO > 0; roughly the lag at failure time) | Unaffected |
| Sync to 1 of 1 | + 1 RTT + follower fsync (same-AZ about 0.5-1 ms RTT; cross-AZ about 1-2 ms; cross-region often 60-150 ms) | RPO = 0 for acknowledged commits | Writes block unless you add a second sync candidate |
| Sync quorum (`ANY 1 (a,b)`) | + 1 RTT to the fastest follower | RPO = 0 as long as one of the acking nodes survives | Survives one follower failure |
| Semi-sync with timeout | + 1 RTT normally | RPO = 0 only while healthy | Degrades to async silently |

Strong claim worth memorizing: synchronous replication to exactly one follower gives you RPO=0 only if you then promote *that* follower. If the leader and the sync follower fail together, or you promote a different async replica, you lose data. Formally: a commit acknowledged by a set S of nodes survives as long as you promote a member of S. Systems with consensus (Raft, Paxos) make this automatic by requiring a majority both to commit and to elect, so any elected leader holds all committed entries.

### 4.4 Replication lag and its anomalies

Lag is not a rare event. Sources: a long-running transaction on the replica that conflicts with replay (Postgres cancels the query after `max_standby_streaming_delay`, default 30 s, unless `hot_standby_feedback` is on, which instead bloats the primary), single-threaded WAL replay behind a bulk update, network throttling, a replica running a heavy backup or analytics query, cold caches after a restart. Typical healthy lag is milliseconds; tails are seconds to minutes. Plan for p99.9, not the mean.

Little's-law view: with write rate `lambda` (bytes/s) and replay capacity `mu` (bytes/s), lag grows without bound whenever lambda > mu, and with utilization rho = lambda/mu approaching 1 the lag follows the same hockey-stick curve as any queue (you can reproduce it with `sdm sim queue`).

The three canonical anomalies of reading from asynchronous followers (Kleppmann, DDIA ch. 5; the formal names come from Terry et al., 1994):

```mermaid
sequenceDiagram
    participant U as User
    participant App
    participant P as Primary
    participant R as Replica (lagging 800 ms)
    U->>App: POST /comment
    App->>P: INSERT
    P-->>App: ok
    App-->>U: 302 redirect to /thread
    U->>App: GET /thread
    App->>R: SELECT comments
    R-->>App: (comment missing)
    App-->>U: page without the comment
```

| Anomaly | Definition | Example | Mitigation |
|---|---|---|---|
| Read-your-writes (RYW) violation | A session does not see its own earlier write | Edit profile, refresh, old value | Route that user's reads to the primary for a window longer than p99 lag after any write; or track the LSN/GTID of the session's last write and only read from a replica whose replayed position is at least that (MySQL: `session_track_gtids` and `WAIT_FOR_EXECUTED_GTID_SET`; Postgres: compare `pg_last_wal_replay_lsn()` to the stored LSN, or use `remote_apply` for that transaction); or read from primary for data the user owns |
| Monotonic-reads violation | A session reads newer data then older data (time goes backward) | Refresh shows comment, refresh again it vanishes, because the second query hit a more-lagged replica | Pin a session to one replica (hash of user id), or carry a "high-water mark" LSN/timestamp and refuse replicas behind it |
| Consistent-prefix violation | Writes that are causally ordered are seen out of order | Reader sees an answer before the question; arises when different partitions replicate independently | Keep causally related data in the same partition, or carry causal metadata (version vectors, dependency tracking) |

The other two session guarantees from Terry et al.: monotonic writes (a session's writes are applied in order) and writes-follow-reads (a write is ordered after the reads that influenced it).

Mitigation cost table:

| Strategy | Primary load | Complexity | Failure mode |
|---|---|---|---|
| "Read from primary for 5 s after a write" (cookie/timestamp) | Low increase | Trivial | Fails if lag exceeds the window; user on a second device gets no protection |
| LSN/GTID token, replica waits or falls back | Low | Medium | Replica stalled means every read falls back to primary: sudden primary overload (a metastable pattern) |
| Sync replication to all readers (`remote_apply`) | None | Low | Write latency and availability coupled to the slowest sync replica |
| Always read critical paths from primary | High | Trivial | Defeats the point of replicas for those paths |
| Per-request staleness budget (`max_staleness`), fall back to primary | Medium | Medium | Needs lag monitoring that is itself timely |

Operational rule: monitor lag in both bytes and seconds. Bytes-behind can be zero on an idle primary while a timestamp-based lag metric grows spuriously (no WAL arriving), so use a heartbeat table written every second (as `pt-heartbeat` does) to get a trustworthy time-lag.

Lag also interacts with the load balancer: a replica with lag above threshold must be ejected from the read pool, and the pool must not shrink to zero silently (fall back to primary, and alert).

### 4.5 Failover

Failover is a distributed-systems problem disguised as an ops task. Stages: detect, decide, promote, reconfigure, redirect, repair the old leader.

```mermaid
sequenceDiagram
    participant Old as Old primary
    participant Mon as Monitor / consensus store
    participant R1 as Replica 1 (LSN 100)
    participant R2 as Replica 2 (LSN 97)
    participant Cl as Clients
    Note over Old,Mon: partition begins
    Mon->>Mon: heartbeat timeout (N seconds)
    Mon->>R1: promote (highest LSN)
    R1->>R1: new timeline, accepts writes
    Mon->>R2: repoint to R1
    Mon->>Cl: update VIP / DNS / proxy
    Note over Old: still alive, still accepting writes from clients that did not move
    Old->>Old: split brain unless fenced
```

**Detection.** A node that does not respond cannot be distinguished from a node that is slow or partitioned. Timeout choice trades false positives (unnecessary failover, flapping, outages caused by the failover itself) against detection delay. Patroni, a widely used Postgres HA manager, keeps the leader key in an external consensus store (etcd, Consul, ZooKeeper) as a TTL lease; its defaults at the time of writing are around 30 s TTL with a 10 s loop, so detection plus promotion typically lands in the 10-60 s range. Treat these as approximate and check the current docs. Managed offerings quote tens of seconds to a couple of minutes.

**Decision.** Who decides must itself be fault tolerant, which means a consensus store or a majority of observers (Redis Sentinel uses a quorum of sentinels; MongoDB's replica set election is Raft-like with majority voting; Patroni uses etcd). A two-node setup with an automatic failover and no third vote cannot be safe: each side of a partition sees only itself. Always use an odd number of voters, spread over failure domains.

**Promotion.** Choose the replica with the highest replayed position (Postgres LSN; MySQL highest executed GTID set). Promoting a lagging replica silently discards the difference. In Postgres, promotion starts a new timeline (`pg_promote()` since 12); the old primary can be rejoined using `pg_rewind` if it has not diverged beyond rewindable WAL, else re-cloned.

**RPO and RTO.**

* RPO (recovery point objective): amount of acknowledged data you may lose. Async replication: roughly the replication lag at the moment of failure, so RPO > 0, commonly sub-second to seconds, unbounded in pathological cases. Sync quorum: 0.
* RTO (recovery time objective): time the service is unavailable for writes. RTO = detection timeout + election/decision + promotion (WAL replay of any unapplied backlog, which for a heavily lagging replica can be long) + client redirection (DNS TTL, connection pool reconnect, VIP move, proxy update) + warm-up (cold caches).

**Split brain and fencing.** If the old primary is merely partitioned, it will continue to accept writes from clients that can still reach it. Mitigations, in increasing strength:

1. Make the old primary demote itself when it cannot renew its lease with the consensus store (Patroni does this: a leader that cannot update the leader key restarts as a replica). Relies on the node's own clock and process being healthy; a paused process (GC pause, VM freeze, `SIGSTOP`) wakes up believing it still holds the lease.
2. STONITH ("shoot the other node in the head"): power off or isolate the node through an out-of-band channel (cloud API to stop the instance, IPMI, revoke security group) *before* promoting. Safe if the fencing call is confirmed.
3. **Fencing tokens**: every lease grant carries a monotonically increasing number (the epoch or term). The storage layer or downstream resource rejects any request carrying a token older than the largest it has seen. This is the only approach that is correct even when the old leader is paused and wakes up late. This is the argument in Kleppmann's essay "How to do distributed locking" (2016), and the same mechanism is Raft's term number and Postgres's timeline id, applied at the replication layer.
4. Make the data layer refuse: connection-string or proxy routing by epoch, storage-level write fences (for example, revoking the old node's network-attached volume attachment).

The cheapest principle: a leader's authority must be *verifiable by the resource it writes to*, not self-asserted.

Failure example of a mis-sized lease: a 30 s lease and a 10 s stop-the-world pause is fine; a 30 s lease and a 45 s VM live-migration freeze yields two leaders unless writes are fenced.

### 4.6 Multi-leader and conflict resolution

Use cases: multi-region active-active writes (each region has a local leader, cross-region replication async), offline-capable clients (every device is a leader), collaborative editing. Cost: concurrent writes to the same item at different leaders are possible, so a conflict policy is mandatory. Also, auto-increment keys, unique constraints, triggers and cross-row invariants are all unsafe across leaders.

| Resolution | Mechanism | Data loss | Notes |
|---|---|---|---|
| Avoid | Route all writes for a given item to one leader (home region per user) | None | Strongly preferred; this is what most "multi-region" systems really do |
| Last-write-wins (LWW) | Highest timestamp wins | Silently drops concurrent writes; with clock skew of 100 ms, a "later" write can lose to an earlier one | Cassandra's default per-cell; fine only for idempotent overwrites or immutable-once-written data |
| Version vectors | Per-replica counters detect concurrency exactly; concurrent versions are kept as siblings | None | Application or a merge function must reconcile; Dynamo returns siblings to the client |
| Application-level merge | Custom function (union of shopping cart, max of counters) | Depends | Dynamo's shopping cart merge is the textbook example, including its resurrected-deleted-item flaw |
| CRDTs (preview) | Data types whose merge is commutative, associative, idempotent (G-counter, PN-counter, OR-set, LWW-register, sequence CRDTs for text) | None, converges by construction | Shapiro et al. (2011). Metadata growth and the limited set of invariants expressible (no "balance >= 0") |
| Operational transformation | Transform concurrent ops against each other | None | Used in some collaborative editors; hard to get right |

Timestamps vs causality: wall clocks across machines can differ by milliseconds under NTP (and by far more when things go wrong), and LWW treats the clock as truth. Logical clocks (Lamport 1978) give a total order consistent with causality but cannot detect concurrency; vector clocks / version vectors (per-replica counters) detect it exactly at the cost of metadata proportional to the number of writers. Hybrid logical clocks (used by CockroachDB, among others) combine physical time with a logical counter to stay close to wall time while respecting causality.

Version-vector comparison (compiled and run with `rustc --edition 2024`):

```rust
use std::collections::BTreeMap;
use std::cmp::Ordering;

type VersionVector = BTreeMap<&'static str, u64>;

#[derive(Debug, PartialEq)]
enum Causality { Equal, Before, After, Concurrent }

/// Partial order on version vectors: a <= b iff every counter in a is <= the one in b.
fn compare(a: &VersionVector, b: &VersionVector) -> Causality {
    let (mut a_le_b, mut b_le_a) = (true, true);
    for k in a.keys().chain(b.keys()) {
        match a.get(k).unwrap_or(&0).cmp(b.get(k).unwrap_or(&0)) {
            Ordering::Less => b_le_a = false,
            Ordering::Greater => a_le_b = false,
            Ordering::Equal => {}
        }
    }
    match (a_le_b, b_le_a) {
        (true, true) => Causality::Equal,
        (true, false) => Causality::Before,
        (false, true) => Causality::After,
        (false, false) => Causality::Concurrent,
    }
}

fn merge(a: &VersionVector, b: &VersionVector) -> VersionVector {
    let mut out = a.clone();
    for (k, v) in b { let e = out.entry(k).or_insert(0); *e = (*e).max(*v); }
    out
}

fn main() {
    let v1: VersionVector = [("A", 2), ("B", 1)].into();
    let v2: VersionVector = [("A", 2), ("B", 3)].into();
    let v3: VersionVector = [("A", 3), ("B", 1)].into();
    println!("{:?}", compare(&v1, &v2)); // Before: v2 descends from v1
    println!("{:?}", compare(&v2, &v3)); // Concurrent: siblings, needs merge
    println!("{:?}", merge(&v2, &v3));   // {A:3, B:3}
    assert_eq!(compare(&v1, &v1), Causality::Equal);
    assert_eq!(compare(&v3, &v1), Causality::After);
}
```

### 4.7 Leaderless replication: Dynamo-style quorums

Described in the Dynamo paper (DeCandia et al., SOSP 2007) and reproduced in Cassandra and Riak. Each key is stored on N nodes (its preference list on a consistent-hash ring). A write is sent to all N and succeeds when W acknowledge; a read queries R replicas (often all N, waiting for R) and returns the newest by version. The overlap rule is **R + W > N**, which guarantees the read set and the latest acknowledged write set intersect in at least one node. N=3, W=2, R=2 tolerates one node down for both reads and writes.

For random replica subsets, the probability that a read at the instant after a write misses the write (before any background propagation) is

    P(stale) = C(N - W, R) / C(N, R)

which is 0 when R + W > N. The simulation below confirms the formula (for example N=5, W=2, R=2 gives 3/10) and shows why W=1, R=1 is the "fast and wrong" corner. This is an upper bound on staleness at t=0; real systems also propagate asynchronously, so staleness decays with time. `sdm sim replication` explores the availability/staleness trade with random node failures.

```rust
/// Deterministic xorshift so results are reproducible.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 { (self.next() >> 11) as f64 / (1u64 << 53) as f64 }
}

/// Each replica stores the highest version it has seen.
/// A write picks a random set of `w` replicas to ack in time; the rest get it "later" (never, here).
/// A read contacts `r` random replicas and returns the max version seen.
fn stale_read_probability(n: usize, w: usize, r: usize, trials: u32, seed: u64) -> f64 {
    let mut rng = Rng(seed);
    let mut stale = 0u32;
    for _ in 0..trials {
        let mut replicas = vec![1u64; n]; // everyone holds v1
        let mut idx: Vec<usize> = (0..n).collect();
        for i in 0..w { // partial Fisher-Yates: first w are the ack set
            let j = i + (rng.next() as usize) % (n - i);
            idx.swap(i, j);
        }
        for &i in &idx[..w] { replicas[i] = 2; } // v2 written to W replicas only
        for i in 0..r {
            let j = i + (rng.next() as usize) % (n - i);
            idx.swap(i, j);
        }
        let seen = idx[..r].iter().map(|&i| replicas[i]).max().unwrap();
        if seen != 2 { stale += 1; }
    }
    stale as f64 / trials as f64
}

fn main() {
    let n = 5;
    for (w, r) in [(1, 1), (1, 3), (2, 2), (3, 3), (5, 1), (1, 5)] {
        let p = stale_read_probability(n, w, r, 200_000, 42);
        let overlap = if w + r > n { "W+R>N" } else { "W+R<=N" };
        println!("N={n} W={w} R={r} {overlap:<7} stale reads {:.3}", p);
    }
    let _ = Rng(1).unit();
}
```

Machinery that makes a leaderless store converge:

* **Sloppy quorum and hinted handoff.** If some of the N home nodes are unreachable, the write goes to the next healthy nodes on the ring, which store a *hint* and forward it when the home node returns. This raises write availability but breaks the R + W > N guarantee, since the W acks may not be on any of the nodes a later read contacts. The Dynamo paper describes it; Cassandra implements hinted handoff with a bounded hint window (the default window is a few hours, configurable), after which a repair is required.
* **Read repair.** When a read sees divergent versions among the replicas it contacted, the coordinator writes the newest back to the stale ones. Repairs only data that is read.
* **Anti-entropy.** Background comparison of replica contents using Merkle trees (hash trees over key ranges) so that only differing ranges are exchanged; Cassandra's `nodetool repair` is the operator-triggered version and must run at least once within the tombstone grace period (`gc_grace_seconds`, default 10 days) or deleted data can resurrect.
* **Tunable consistency**: clients choose per request. Cassandra's levels include `ONE`, `QUORUM`, `LOCAL_QUORUM` (quorum within the local data center, avoids cross-DC latency), `EACH_QUORUM`, `ALL`, and `ANY` (accept a hint as an ack).

Important correction to a common belief: **R + W > N does not give linearizability.** Counter-examples include: (a) a write that fails after reaching fewer than W replicas is not rolled back, so a later read may return it, or may not; (b) during a write in flight, reader 1 hits the replica that already has the new value, then reader 2 starts after reader 1 returned but hits two replicas without it, a real-time violation; (c) sloppy quorums; (d) timestamp-based LWW resolution with skewed clocks picks the wrong winner; (e) a node restored from a stale backup reduces the count of replicas holding the latest value. Fixing (b) requires the read to write back the value it will return to a quorum before returning (the ABD register protocol, Attiya, Bar-Noy, Dolev 1995), at the cost of an additional round trip. Cassandra offers linearizable operations only through lightweight transactions (Paxos-based compare-and-set, roughly 4 round trips), used for things like unique username claims.

### 4.8 Quorum storage as a design example

Aside on a different design: Amazon Aurora separates compute from storage and replicates the log to six storage copies across three Availability Zones, acknowledging a write after 4 of 6 and reading with 3 of 6 (Verbitski et al., SIGMOD 2017). It is a useful example of choosing W and R by quorum arithmetic (W=4, R=3, N=6, so W+R>N, and 2W>N prevents conflicting writes) to survive the loss of an AZ plus one more node for reads.

## 5. Partitioning (sharding)

### 5.1 Strategies

| Strategy | Placement rule | Range scans | Balance | Resharding cost | Weakness |
|---|---|---|---|---|---|
| Range | Contiguous key ranges per shard (Bigtable tablets, HBase regions, Spanner splits, CockroachDB ranges, MongoDB ranged shard keys) | Efficient | Poor with monotonic keys (all inserts hit the last range); needs splitting and balancing | Split/merge ranges; moves only the affected range | Hot tail for timestamps and auto-increment ids |
| Hash mod N | `hash(key) mod N` | None (needs scatter) | Good | Terrible: for N to N+1, a fraction N/(N+1) of keys move | Do not use unless N is fixed forever |
| Fixed slots (hash to many slots, slots to nodes) | `slot = hash(key) mod S` with S fixed and large (Redis Cluster S = 16,384 using CRC16; many in-house systems use 1,024 to 4,096); a map assigns slots to nodes | None | Good if S >> nodes | Move whole slots; fraction moved is near-ideal | Slot count is a hard cap on shard count; need a directory |
| Directory / lookup | Explicit table key (or tenant) to shard | Depends | Fully controllable (move one hot tenant) | Move entries individually | Directory is a critical, cacheable dependency; one more hop |
| Consistent hashing with vnodes | Nodes own many points on a hash ring; key goes to the next clockwise point | None | Improves with vnodes | Only about 1/(N+1) of keys move when adding a node | Needs vnodes for balance, metadata, repair complexity |
| Rendezvous (HRW) | Key goes to the node maximizing `hash(key, node)` | None | Good | About 1/(N+1) of keys move | O(N) per lookup (fine for tens to hundreds of nodes) |
| Jump consistent hash | Arithmetic over a 64-bit key, no memory | None | Excellent | About 1/(N+1) | Buckets numbered 0..N-1; only add/remove at the end, no arbitrary node removal; no replication placement |

Consistent hashing was introduced by Karger et al. (1997); rendezvous hashing by Thaler and Ravishankar (1998); jump hash by Lamping and Veach (2014).

#### Mechanics of the ring

```mermaid
flowchart LR
    subgraph Ring["hash space 0 .. 2^64, wraps"]
      direction LR
      A1((A.1)) --> B1((B.1)) --> A2((A.2)) --> C1((C.1)) --> B2((B.2)) --> C2((C.2)) --> A1
    end
    K[key k hashes between A.2 and C.1] --> C1
```

With one point per node, the owned arc lengths follow roughly an exponential spacing distribution, so the largest node owns on the order of `ln N` times the mean (the maximum of N spacings on a circle is about (ln N)/N). That is why single-token rings are imbalanced. With V vnodes per node the load standard deviation falls like `1/sqrt(V)`, so V around 100-256 gives a few percent imbalance. Vnodes also spread a failed node's load across all survivors instead of dumping it on one neighbor. The cost is more metadata and, for systems with per-token repair, more ranges to repair (Cassandra moved its default `num_tokens` from 256 down to 16 in 4.0, using a token allocation algorithm to keep balance with fewer tokens).

Compiled output of the ring below (hash-dependent values are approximate and will differ with another hash function): at 1 vnode max/mean was about 2.6 and 4-to-5 nodes moved about 46% of keys; at 16 vnodes about 1.2 and 19%; at 256 about 1.02 and 22%. Ideal is 20%.

```rust
use std::collections::BTreeMap;

/// 64-bit FNV-1a followed by a splitmix64 finalizer (FNV alone clusters on similar strings).
fn hash64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58476d1ce4e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d049bb133111eb);
    h ^ (h >> 31)
}

struct Ring {
    vnodes: u32,
    points: BTreeMap<u64, String>, // ring position -> physical node
}

impl Ring {
    fn new(vnodes: u32) -> Self {
        Ring { vnodes, points: BTreeMap::new() }
    }
    fn add_node(&mut self, node: &str) {
        for v in 0..self.vnodes {
            self.points.insert(hash64(format!("{node}#{v}").as_bytes()), node.to_string());
        }
    }
    fn remove_node(&mut self, node: &str) {
        self.points.retain(|_, n| n != node);
    }
    /// First point clockwise from the key's hash, wrapping to the smallest point.
    fn owner(&self, key: &str) -> &str {
        let h = hash64(key.as_bytes());
        self.points
            .range(h..)
            .next()
            .or_else(|| self.points.iter().next())
            .map(|(_, n)| n.as_str())
            .expect("ring is empty")
    }
    /// Preference list: first `n` DISTINCT physical nodes clockwise (replication).
    fn preference_list(&self, key: &str, n: usize) -> Vec<&str> {
        let h = hash64(key.as_bytes());
        let mut out: Vec<&str> = Vec::new();
        for (_, node) in self.points.range(h..).chain(self.points.range(..h)) {
            if !out.contains(&node.as_str()) {
                out.push(node);
                if out.len() == n {
                    break;
                }
            }
        }
        out
    }
}

fn main() {
    let keys: Vec<String> = (0..200_000).map(|i| format!("user:{i}")).collect();
    for vnodes in [1u32, 16, 256] {
        let mut ring = Ring::new(vnodes);
        for n in 0..4 {
            ring.add_node(&format!("node{n}"));
        }
        let mut load: BTreeMap<&str, usize> = BTreeMap::new();
        let before: Vec<&str> = keys.iter().map(|k| ring.owner(k)).collect();
        for o in &before {
            *load.entry(o).or_default() += 1;
        }
        let mean = keys.len() as f64 / 4.0;
        let max = *load.values().max().unwrap() as f64;
        let before_owned: Vec<String> = before.iter().map(|s| s.to_string()).collect();
        ring.add_node("node4");
        let moved = keys.iter().zip(&before_owned).filter(|(k, b)| ring.owner(k) != b.as_str()).count();
        println!(
            "vnodes={vnodes:>3}  max/mean={:.2}  moved on 4->5 nodes={:.1}% (ideal 20%)",
            max / mean,
            100.0 * moved as f64 / keys.len() as f64
        );
        ring.remove_node("node4");
        let _ = ring.preference_list("user:1", 3);
    }
}
```

And the comparison against modulo placement, plus rendezvous and jump hash (expected output: rendezvous 20.1%, jump 20.1%, mod N 79.9% of keys move when growing 4 to 5 nodes):

```rust
fn mix(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Rendezvous (highest random weight): every node scores the key; highest wins.
fn rendezvous<'a>(key: &str, nodes: &'a [String]) -> &'a str {
    let k = fnv(key);
    nodes.iter().max_by_key(|n| mix(k ^ mix(fnv(n)))).map(|s| s.as_str()).unwrap()
}

/// Jump consistent hash (Lamping & Veach, 2014): buckets are 0..n, no memory, only grows at the end.
fn jump(mut key: u64, buckets: i64) -> i64 {
    let (mut b, mut j) = (-1i64, 0i64);
    while j < buckets {
        b = j;
        key = key.wrapping_mul(2862933555777941757).wrapping_add(1);
        j = ((b + 1) as f64 * ((1u64 << 31) as f64 / (((key >> 33) + 1) as f64))) as i64;
    }
    b
}

fn main() {
    let nodes: Vec<String> = (0..4).map(|i| format!("node{i}")).collect();
    let mut grown = nodes.clone();
    grown.push("node4".into());
    let n = 100_000;
    let (mut moved_r, mut moved_j, mut moved_mod) = (0, 0, 0);
    for i in 0..n {
        let key = format!("order:{i}");
        if rendezvous(&key, &nodes) != rendezvous(&key, &grown) { moved_r += 1; }
        let h = mix(fnv(&key));
        if jump(h, 4) != jump(h, 5) { moved_j += 1; }
        if h % 4 != h % 5 { moved_mod += 1; }
    }
    let pct = |m: i32| 100.0 * m as f64 / n as f64;
    println!("rendezvous {:.1}%  jump {:.1}%  hash mod N {:.1}%  (ideal 20%)", pct(moved_r), pct(moved_j), pct(moved_mod));
}
```

Use `sdm sim shard --scheme mod|range|consistent|rendezvous|jump --vnodes V --nodes N --keys K --dist zipf:S --add-node` to produce the same curves for the lab; note it adds skew to the key distribution, which no hashing scheme can fix (it balances *keys*, not *load*).

### 5.2 Choosing a shard key

The shard key decides which queries are single-shard (fast, transactional) and which are scatter-gather. Criteria, in order:

1. **Query isolation.** The majority (say 95%+) of hot-path queries and all multi-row transactions should include the shard key. Otherwise every request fans out.
2. **Cardinality and uniformity.** Many more distinct values than shards; no value carrying a large fraction of traffic.
3. **Immutability.** Changing a row's key means moving it across shards (a distributed delete+insert).
4. **Non-monotonic under hashing, or a deliberate range design.** Monotonic keys (timestamps, auto-increment) with range partitioning create a write hot spot on the newest range.
5. **Co-location of related entities.** Children share the parent's key (`order_items` carry `user_id` or `order_id`-derived shard) so joins and transactions stay local.

| Domain | Candidate key | Verdict |
|---|---|---|
| E-commerce orders | `order_id` | Even, but "list my orders" scatters across all shards |
| E-commerce orders | `user_id` | "My orders" is single-shard; heavy buyers and B2B accounts may skew; order lookup by order id needs a global index or an embedded shard hint |
| SaaS | `tenant_id` | Perfect isolation, but one whale tenant can exceed a node: need directory placement and a plan to split a tenant |
| Chat | `room_id` | Room history single-shard; a 1M-member broadcast room is hot |
| Metrics | `(series_id, time_bucket)` | Spreads writes, keeps a series-window scan local |
| Social graph | `user_id` of the follower | Fan-out reads of a celebrity's followers are skewed |

A pragmatic embedding: put the shard in the identifier. For example 64-bit ids composed of `[41 bits time | 10 bits shard | 12 bits sequence]` (Snowflake-style), so any id routes without a directory and ids still sort roughly by time.

### 5.3 Hot shards and celebrity keys

Real key popularity is power-law: with Zipf exponent s about 1, the top 1% of keys draw a large share of requests (for a million keys and s=1 the top 1% is about half of the traffic). Hashing balances the number of keys per shard, not the traffic, so a single key sets a floor: a shard that owns a key with fraction f of total traffic T has load at least `f * T` regardless of N.

Mitigations, in order of preference:

| Technique | How | Trade-off |
|---|---|---|
| Cache in front | Absorb hot reads (see the caching module) | Does nothing for hot writes |
| Request coalescing / batching | Merge duplicate in-flight reads; batch counter increments in the app tier and flush periodically | Slight delay; lost increments if the batcher crashes without a log |
| Key salting / write sharding | Hot key `K` becomes `K#0..K#m-1` chosen at random on write; reads gather all m and merge | Reads cost m times; applies to counters, sets, append-only feeds |
| Split the hot entity | Per-entity sub-partitions (celebrity's followers in a dedicated structure) | Special-case code, detection of who is "hot" |
| Dedicated or isolated shard | Directory-based placement of whales | Operational special case |
| Adaptive capacity (DynamoDB) | The service isolates hot partitions and redistributes throughput | Not magic: a single item remains bounded by a per-partition limit (DynamoDB's documented per-partition ceilings are on the order of 3,000 read capacity units and 1,000 write capacity units per second) |

Detection: per-shard QPS and CPU (not only the mean), top-K key sketches (count-min sketch or space-saving) sampled at the router, and the ratio max/mean (alert above about 1.5).

### 5.4 Global secondary indexes

If data is sharded by `user_id`, then "find user by email" has no shard key. Two designs (Kleppmann, DDIA ch. 6):

| Index type | Layout | Read | Write | Consistency |
|---|---|---|---|---|
| Local (document-partitioned) | Each shard indexes only its own rows | Scatter-gather to all shards | Single shard, cheap | Strongly consistent with the row |
| Global (term-partitioned) | Index itself partitioned by indexed value | One shard for an equality lookup | Touches the data shard and the index shard (a distributed write) | Usually asynchronous: eventually consistent (DynamoDB global secondary indexes are eventually consistent; local secondary indexes allow strong reads) |

Scatter-gather cost: if each shard's p99 latency is L and a request must wait for all F shards, the probability that at least one is slower than L is `1 - 0.99^F`. For F=10 that is about 10%, for F=100 about 63%. This is the tail-at-scale effect (Dean and Barroso, "The Tail at Scale", CACM 2013): fan-out turns a shard's p99 into your median. Hedged requests and tight timeouts reduce but do not remove it.

A third design that appears in practice: a **lookup table** (`email -> user_id`), itself sharded by email, maintained by the application with a unique constraint enforced on that table (this is Vitess's "lookup vindex" idea). Writes become a two-shard operation; do it in an order that tolerates a crash between steps (insert the lookup row first, treat orphans as garbage to be reaped).

### 5.5 Online resharding

You will need to change the number of shards under live traffic. Procedure, with the invariant "no acknowledged write is lost and none is applied twice":

```mermaid
stateDiagram-v2
    [*] --> Steady: routing v1 (4 shards)
    Steady --> Snapshot: create target shards, record start position
    Snapshot --> CatchUp: bulk copy rows (consistent snapshot)
    CatchUp --> CatchUp: stream changes (CDC / logical replication)
    CatchUp --> Verify: lag below threshold
    Verify --> CatchUp: mismatch found, repair
    Verify --> Cutover: checksums match per range
    Cutover --> Steady2: freeze writes to moving ranges, drain lag, flip routing to v2 (epoch+1)
    Steady2 --> Cleanup: reverse stream as rollback path, then delete moved rows
    Cleanup --> [*]
```

1. **Provision and map.** Create target shards. Decide the movement plan so that only the minimum set of keys moves (with fixed slots, assign whole slots from old shards to new ones; 4 to 6 shards ideally moves 1/3 of the data, whereas `hash mod 4` to `hash mod 6` moves about 2/3, since only residues 0-3 of each period of 12 stay put).
2. **Snapshot plus change stream.** Take a consistent snapshot (Postgres: an exported snapshot paired with a logical replication slot, or `pg_dump --snapshot`; the slot guarantees no change between snapshot and stream is missed), bulk-load the target, then apply the change stream from the recorded position. This is the same shape as setting up a logical replica.
3. **Dual writes: avoid or restrict.** Application-level dual writes (write old and new) are tempting, but two writes are not atomic: a crash between them, or a failure of one, leaves silent divergence, and concurrent updates can apply in different orders on the two sides. If used, make writes idempotent and versioned, and keep the old shard authoritative until verification. A change stream from the source's log is safer than dual writes because it has the source's commit order.
4. **Verify.** Compare row counts and order-independent checksums per key range or slot between source and target (`sdm util checksum` is an XOR of per-row hashes, so it is order independent; its weakness is that an XOR of identical pairs cancels, so also compare counts and a second hash, or a sum, in practice). Run verification while the stream is live by comparing at a known position, or pause writes for tiny ranges.
5. **Cutover.** For each moving slot: block new writes briefly (hundreds of ms to seconds), wait for the stream to drain, verify position equality, flip the routing entry with an incremented epoch, release writes to the new owner. The epoch must be checked by the shards: a stale router (one that missed the update) that sends a write to the old shard must be rejected (**fencing again**), otherwise writes land on the old copy and are lost.
6. **Rollback path.** Reverse the replication stream (new to old) for a soak period so that cutover can be undone without data loss.
7. **Cleanup.** After the soak period, delete moved rows from the old shards in small batches (large deletes create bloat and replication lag).

Real tooling for this exact pattern: Vitess (`MoveTables`, `Reshard`, built on VReplication), Citus (shard rebalancer), MongoDB's balancer (chunk migration; the default maximum chunk size is 128 MB in recent versions, 64 MB in older ones; MongoDB 5.0 added online resharding of the shard key), Redis Cluster (slot migration with `MIGRATE` and `ASK` redirects), Cassandra (bootstrap and streaming on node add).

Failure modes: stream lag never drains because the write rate exceeds apply throughput on the target (throttle the bulk copy and size the target for 2x steady load); sequences/auto-increment collisions across the old and new shards (use globally unique ids); hot-row contention during cutover; a missing foreign-key or unique constraint that only held globally; backfill that saturates source I/O and spikes user latency (rate limit by latency SLO).

### 5.6 Cross-shard queries and transactions

Cross-shard **reads**: scatter-gather, merge (sort, top-k, aggregate partials: sum of sums, count of counts, average as sum and count). Cost is the fan-out tail effect above plus the coordinator's memory for merges. Cross-shard joins: broadcast the small side to all shards, or repartition (shuffle) both sides by the join key; or denormalize so the join is not needed.

Cross-shard **writes** and atomicity:

| Approach | Atomic? | Isolated? | Cost | Failure behaviour |
|---|---|---|---|---|
| Avoid by data modeling (co-locate) | Yes (local transaction) | Yes | None | Best option |
| Two-phase commit (2PC) | Yes | Yes if locks are held until commit | At least 2 round trips plus a durable log write per participant; locks held across both phases; throughput falls and tail latency rises | If the coordinator dies after participants vote yes, they are blocked ("in doubt") holding locks until the coordinator recovers. Postgres exposes `PREPARE TRANSACTION` / `COMMIT PREPARED` (disabled by default: `max_prepared_transactions = 0`); an orphaned prepared transaction blocks vacuum and holds locks indefinitely |
| Consensus-backed 2PC (Spanner, CockroachDB) | Yes | Yes (serializable) | Participants and coordinator are replicated by Paxos/Raft, so the coordinator no longer is a single point of failure; extra consensus round trips | Survives node loss; blocks only on loss of a majority in a group |
| Saga (Garcia-Molina and Salem, 1987) | Eventually (via compensation) | No | A sequence of local transactions with compensating actions | Intermediate states are visible; compensation must be idempotent and always possible; handle "cannot compensate" (email already sent) with semantic design |
| Outbox + idempotent consumers | At-least-once delivery, effectively-once processing | No | Local transaction writes data and an outbox row; a relay publishes | Duplicates must be tolerated; ordering per key only |

Why avoid distributed transactions: they couple the availability of all participants (probability both of two 99.9% nodes are up is about 99.8%; with 5 participants about 99.5%), add latency on the critical path, hold locks across network round trips (contention grows quickly, roughly quadratically in lock hold time), and are operationally difficult to debug. The industry experience (and Helland's "Life Beyond Distributed Transactions", 2007) is to model the transaction boundary as one entity or one partition, and use sagas and idempotent messaging between boundaries.

Saga design checklist: each step has a compensating step; steps and compensations are idempotent (idempotency key per saga instance); the saga state is persisted; a timeout path exists; use "pending" states (reserve, then confirm) to avoid exposing intermediate values as final; observability per saga id.

## 6. Consistency models, precisely

Two distinct vocabularies get mixed. **Isolation levels** (read committed, repeatable read/snapshot isolation, serializable) describe what *concurrent transactions* see of each other. **Consistency models** (linearizability, causal, eventual) describe what *replicas and clients* see of the order of operations on the replicated object. Strict serializability is both: serializable transactions that also respect real-time order. Berenson et al. (1995) is the classic critique of the ANSI isolation definitions; Postgres `SERIALIZABLE` implements serializable snapshot isolation (SSI), and plain snapshot isolation permits **write skew** (two transactions each read an overlapping set and write disjoint rows, breaking an invariant like "at least one doctor on call").

```mermaid
flowchart TB
    SS[Strict serializability] --> LIN[Linearizability: single object, real-time order]
    SS --> SER[Serializability: multi-object transactions, any total order]
    LIN --> SEQ[Sequential consistency: one total order consistent with each process order]
    SEQ --> CAU[Causal consistency: causally related ops ordered, concurrent ops may differ]
    CAU --> SES[Session guarantees: RYW, monotonic reads, monotonic writes, writes-follow-reads]
    SES --> EVT[Eventual consistency: replicas converge if writes stop]
```

(The arrows indicate "implies"; SER and LIN are incomparable. Session guarantees are individually implied by causal consistency.)

| Model | Guarantee | Cost | Where you see it |
|---|---|---|---|
| Linearizable (Herlihy and Wing, 1990) | Every operation appears to take effect atomically at one instant between its invocation and response, and that order respects real time; a read that starts after a write completes sees it | Needs coordination on every operation (consensus or a single leader); latency at least a quorum RTT; unavailable on the minority side of a partition | etcd, ZooKeeper writes, Spanner, a single Postgres primary (reads on the primary), DynamoDB strongly consistent reads (single region), CockroachDB |
| Sequential | A single total order consistent with each process's order but not necessarily real time | Weaker; rarely offered by name | ZooKeeper reads (sequentially consistent unless `sync` is issued) |
| Causal | If A happened-before B (same session, or B read A's effect), everyone sees A before B; concurrent operations may be seen in different orders | Metadata (dependency tracking, vector clocks); can remain available under partition (it is the strongest model achievable with total availability, see the research by Bailis and others; Mahajan et al. 2011) | MongoDB causally consistent sessions, COPS, Cosmos DB session level |
| Session guarantees | RYW, monotonic reads, etc. (Terry et al., 1994) | Cheap: session affinity or a token | Cosmos DB, MongoDB sessions, app-level LSN tokens |
| Eventual | Replicas converge when updates stop; nothing about what you see before | Cheapest | DNS, Cassandra at `ONE`, DynamoDB default reads, async replicas |

A linearizability-vs-ordering test you can run mentally: Alice's write returns; Bob, after hearing from Alice by phone, reads. Linearizable: Bob must see it. Causal-only systems might not if Bob's session has no causal link to Alice's write (the phone call is an external channel). That "hidden channel" is exactly what linearizability covers and causal does not.

Linearizability is needed for: uniqueness constraints (usernames), leader election and locks (with fencing), account balance checks done as read-then-write without a transaction, and any "check then act" across clients. It is not needed for: feeds, like counts, search results, analytics, caches, most reads.

### 6.1 CAP and PACELC, stated correctly

**CAP.** Conjectured by Brewer (2000), proved by Gilbert and Lynch (2002) for a specific formalization: in an asynchronous network, no implementation of a read/write register can guarantee both linearizability (C) and that every request to a non-failing node eventually gets a response (A) while the network may drop arbitrarily many messages (P). Operational statement: **when a partition occurs, a replicated system must choose between refusing some requests (CP) and serving possibly stale or divergent answers (AP).** When there is no partition, CAP says nothing.

Common misconceptions:

* "Pick any two of three." P is not optional in a distributed system over a real network; the choice is C or A *during a partition*. A "CA" system is a single node, or one that fails to be tolerant of partitions.
* "A database is CP or AP." The choice is per-operation and per-configuration (Cassandra at `QUORUM` vs `ONE`; MongoDB with `w:majority` vs `w:1`; a Postgres sync replica config).
* "C in CAP is the C in ACID." CAP's C is linearizability; ACID's C is application invariants; ACID's I is isolation.
* "Availability" in CAP is a strong, total notion (every non-failed node responds), unlike an SLA's 99.9%. A CP system that keeps serving the majority side is highly available in practice yet not "A" in the theorem.
* "Eventual consistency means AP is free." AP systems must reconcile conflicts (Section 4.6); the cost reappears in application code.
* CAP ignores latency. Kleppmann ("A Critique of the CAP Theorem", 2015) argues for replacing it with delay-sensitive formulations.

**PACELC** (Abadi, 2012): if there is a **P**artition, choose **A** or **C**; **E**lse (normal operation), choose **L**atency or **C**onsistency. This captures the more important everyday trade: even without partitions, replicating synchronously costs round trips. Classification examples, offered as the *default configuration*, not a law: Dynamo and Cassandra are PA/EL; Spanner and CockroachDB are PC/EC; MongoDB defaults are often described as PA/EC; PNUTS is PC/EL. Treat labels as indicative; configuration flips them.

### 6.2 Spanner, TrueTime and NewSQL

Spanner (Corbett et al., OSDI 2012) shards data into ranges, each replicated with Paxos across zones or regions; transactions spanning groups use 2PC where each participant is itself a Paxos group (so a coordinator failure does not block). To get **external consistency** (strict serializability) it assigns commit timestamps using **TrueTime**, an API that returns an interval `[earliest, latest]` guaranteed to contain absolute time, backed by GPS receivers and atomic clocks in each datacenter, with reported uncertainty on the order of a few milliseconds (the paper reports averages of roughly 1-7 ms). The key rule is **commit wait**: a transaction picks a commit timestamp `s` no earlier than `TT.now().latest` and does not make its writes visible until `TT.now().earliest > s`. Then any transaction that starts after this one finishes necessarily gets a larger timestamp. Latency cost per read-write transaction is about the clock uncertainty, `2 * epsilon` in the worst case. Read-only transactions and snapshot reads at a timestamp need no locks and no coordination.

The lesson: strong consistency across the planet is purchasable with *bounded clock uncertainty*, not with free lunch. CockroachDB, lacking special clock hardware, uses hybrid logical clocks with a configured maximum clock offset (default 500 ms) and handles uncertainty by restarting reads that fall in the uncertainty window; it is serializable by default, and nodes that detect their clock drifting beyond the bound shut themselves down. YugabyteDB and TiDB (with a centralized timestamp oracle, as in Google's Percolator design, Peng and Dabek 2010) make other choices. Calvin (Thomson et al., 2012) is a distinct design that orders transactions deterministically up front to avoid 2PC.

NewSQL trade-offs: SQL, ACID, auto-sharding and auto-failover remove most application sharding logic, but commit latency includes consensus round trips (single-region roughly 2-10 ms; writes needing a cross-region quorum roughly 50-300 ms), schema and keys must include region for geo-partitioning, hot ranges persist (a monotonic primary key still creates a hot range), and serializable systems abort on conflict so applications must retry.

## 7. NoSQL families and when each fits

"NoSQL" is a set of storage engines with different data models and different guarantee defaults. Decide by **access pattern and invariant**, not by hype.

```mermaid
flowchart TD
    Start[What is the dominant access pattern?] --> Q1{Lookup by key, simple values, extreme throughput?}
    Q1 -- yes --> KV[Key-value: Redis, DynamoDB, Riak]
    Q1 -- no --> Q2{Hierarchical documents read and written as a unit, flexible schema?}
    Q2 -- yes --> DOC[Document: MongoDB, Couchbase, Firestore]
    Q2 -- no --> Q3{Huge write volume, known queries by partition key plus range?}
    Q3 -- yes --> WC[Wide-column: Cassandra, ScyllaDB, Bigtable, HBase]
    Q3 -- no --> Q4{Relationship traversal is the query?}
    Q4 -- yes --> G[Graph: Neo4j, or recursive SQL at moderate scale]
    Q4 -- no --> Q5{Append-mostly by time, retention, downsampling?}
    Q5 -- yes --> TS[Time-series: TimescaleDB, InfluxDB, Prometheus TSDB]
    Q5 -- no --> Q6{Large scans and aggregations over few columns?}
    Q6 -- yes --> COL[Columnar OLAP: ClickHouse, BigQuery, Redshift, Parquet]
    Q6 -- no --> Q7{Free-text or faceted search, relevance ranking?}
    Q7 -- yes --> S[Search: Elasticsearch, OpenSearch, Lucene based]
    Q7 -- no --> SQL[Relational: Postgres. Default.]
```

| Family | Model and engine | Strengths | Weaknesses | Choose when | Do not choose when |
|---|---|---|---|---|---|
| Key-value | Hash map over network; Redis in memory (single-threaded command execution, sub-millisecond, order of 100k ops/s per core-ish for simple ops), DynamoDB (managed, partitioned B-tree style) | Simplest, fastest, scale-out | No secondary access paths beyond what you build; value opaque | Sessions, caches, counters, rate limits, feature flags, leaderboards (sorted sets) | You need to query by value attributes |
| Document | JSON/BSON documents; MongoDB (WiredTiger B-tree), 16 MB document limit | Aggregates read in one fetch; schema flexibility; rich secondary indexes | Weak multi-document relationships; update-heavy large documents; unbounded array anti-pattern | Content, catalogs, user profiles, aggregates with one access path | Many-to-many heavy relationships, strict cross-document invariants |
| Wide-column | LSM tree; partition key picks node, clustering key sorts within partition (Cassandra, ScyllaDB, Bigtable, HBase) | Linear write scale (sequential writes to commit log and memtable), multi-DC replication, availability | Query-first modeling, no joins, tombstone pitfalls, read amplification, eventual by default | Time-ordered event/message/IoT/audit data at high write rates with known queries | Ad-hoc queries, strong multi-row transactions, small datasets |
| Graph | Property graph, adjacency lists (Neo4j) | Multi-hop traversals without join explosions | Hard to shard; smaller ecosystem | Fraud rings, recommendations, dependency graphs, knowledge graphs of depth >= 3 | Mostly tabular access; 1-2 hop queries (SQL joins are fine) |
| Time-series | Append-optimized, time-partitioned chunks, compression, retention (TimescaleDB, InfluxDB, Prometheus) | Compression (often 10x or more for regular metrics: Gorilla-style delta encoding is described by Pelkonen et al., VLDB 2015), cheap range queries, rollups | Poor at updates and high series cardinality (cardinality explosion is the main failure) | Metrics, sensor data | Entity-centric transactional data |
| Columnar / OLAP | Column-oriented storage with vectorized execution (ClickHouse, BigQuery, Redshift, Parquet files) | Scan only needed columns; compression 5-20x typical; 100M-1B+ rows/s per node scan rates in good cases (approximate) | Slow point lookups and updates; eventually consistent ingestion | Analytics, dashboards, log analysis | OLTP |
| Search | Inverted index, segment-based (Lucene: Elasticsearch, OpenSearch) | Relevance scoring, faceting, fuzzy matching | Near-real-time not real-time (Elasticsearch refresh default 1 s); no transactional guarantees; do not use as system of record | Text search, log exploration | Primary store |

### 7.1 Data modeling per family

**Cassandra: query-first modeling.** Start from the queries; one table per query; denormalize. The partition key determines placement (hashed with Murmur3 by default), the clustering key sorts rows within a partition. Keep partitions bounded: guidelines (approximate) are under about 100 MB and under about 100,000 cells; unbounded partitions (every event for a device forever) cause hot nodes and slow compaction and repair. Bucket by time.

```sql
-- Query: latest 50 messages of a room, newest first
CREATE TABLE messages_by_room (
  room_id   uuid,
  day       date,          -- bucket: bounds partition size
  ts        timeuuid,
  sender_id uuid,
  body      text,
  PRIMARY KEY ((room_id, day), ts)
) WITH CLUSTERING ORDER BY (ts DESC);
```

The partition key here is the composite `(room_id, day)`, and `ts` is the clustering column. A read of "last 50" touches one partition (and the previous day's if needed). A table for "messages by sender" is a second table, written twice (denormalization is the cost of no joins). Deletes create tombstones that persist for `gc_grace_seconds`; queue-like usage (insert and delete the same row range) leads to scanning many tombstones and failed reads (`tombstone_failure_threshold` default 100,000).

**DynamoDB: access-pattern-first.** Enumerate every access pattern, then design the primary key (partition key `PK` plus sort key `SK`) and a minimal number of GSIs. Single-table design stores heterogeneous entities in one table with overloaded keys so one `Query` fetches related items:

| PK | SK | Entity | Pattern served |
|---|---|---|---|
| `USER#42` | `PROFILE` | user | get user |
| `USER#42` | `ORDER#2026-03-01#9001` | order | list a user's orders by date (`begins_with(SK, "ORDER#")`) |
| `ORDER#9001` | `ITEM#1` | order line | get order items (needs the order id; GSI or a keyed lookup) |

Limits (documented, but check current values): 400 KB maximum item size; a single partition's throughput is bounded as noted earlier; strongly consistent reads are optional on the base table and unavailable on GSIs; `TransactWriteItems` provides ACID across items (up to 100 items per transaction, previously 25) at twice the capacity cost. Cost model is capacity units: a strongly consistent read of up to 4 KB costs 1 RCU, an eventually consistent read half of that, a write of up to 1 KB costs 1 WCU (documented values).

**MongoDB: embedding vs referencing.**

| Choose | When | Example | Risk |
|---|---|---|---|
| Embed | One-to-few, data read together, child has no life of its own, bounded size | Order with its (at most tens of) line items; address in user | Document growth (relocation, 16 MB cap), duplicated data to update, large documents crowding the cache |
| Reference | One-to-many unbounded, many-to-many, data accessed independently, high update rate on the child | Comments on a viral post; product referenced by millions of orders | Multiple round trips or `$lookup` (a join with limited performance at scale), no cross-document foreign keys |
| Hybrid (subset pattern) | Embed the 10 latest, reference the rest | Product with latest reviews embedded | Two write paths |

Rules of thumb: model for the read path; arrays that grow without bound are the canonical bug; the working set (indexes plus hot documents) should fit in RAM. MongoDB multi-document transactions exist (4.0 for replica sets, 4.2 for sharded clusters) but a good document model is the one where you rarely need them. Write and read guarantees are explicit: `writeConcern: {w: "majority"}` plus `readConcern: "majority"` (or `"linearizable"`) for stronger semantics, versus `w:1` where an acknowledged write can be rolled back after a failover. This is the same RPO story as Section 4.5 under another name.

**Redis Cluster.** 16,384 hash slots; slot = `CRC16(key) mod 16384`; each primary owns a subset; clients cache the slot map and follow `MOVED` (permanent) and `ASK` (during migration) redirects. Multi-key operations require all keys in one slot, forced with hash tags: only the substring in `{...}` is hashed, so `{user:42}:cart` and `{user:42}:profile` co-locate (and a tag shared by many keys creates a hot slot). Replication is asynchronous, so failover can lose acknowledged writes (a `WAIT numreplicas timeout` command narrows but does not eliminate the window: it is not a consensus guarantee). A node is flagged failed after a majority of primaries agree it was unreachable for `cluster-node-timeout`, and its replica is promoted by a vote of the primaries with a higher config epoch. Writes accepted by a primary isolated in a minority partition during that window are lost on rejoin: async replication plus failover in miniature.

## 8. Polyglot persistence and change data capture

Different access patterns want different engines: a system of record (Postgres), a cache (Redis), a search index (Elasticsearch), an analytics store (ClickHouse), an event log (Kafka). The danger is **dual writes**: the application writes to the database and then to the search index. These cannot be made atomic; a crash between them, a failure of the second, or two concurrent writers applying in different orders leaves the stores permanently inconsistent with no signal.

Fix: one system of record; all other stores are **derived data** built from its change log.

```mermaid
flowchart LR
    App --> PG[(Postgres, system of record)]
    PG -- WAL / logical decoding --> CDC[CDC connector, e.g. Debezium]
    CDC --> K[[Log: Kafka / Redpanda]]
    K --> ES[(Search index)]
    K --> CH[(Analytics store)]
    K --> Cache[(Cache invalidation)]
    K --> DW[(Warehouse)]
```

* **Log-based CDC** reads the database's replication log (Postgres logical decoding via a replication slot, MySQL binlog) so it observes exactly the committed order with no application changes. Debezium is the common open-source implementation (it publishes to Kafka).
* **Transactional outbox.** The application inserts an event row into an `outbox` table *in the same transaction* as the business change; a relay (poller or CDC) publishes it. Atomic by construction; delivery is at-least-once, so consumers must be idempotent (dedupe by event id or by version).
* **Rebuildability.** Derived stores can be rebuilt from the log or by re-snapshot; this is the test of whether you have a real system of record. Practice it.
* **Ordering and lag.** The derived store is eventually consistent. The user who just saved a record and searches for it will not find it for roughly the pipeline delay (Elasticsearch adds its refresh interval). Design UX and read paths (read-your-writes for the owner from the primary, search for everyone else).
* **Failure modes:** a stalled CDC consumer pins a Postgres replication slot, retaining WAL until the primary's disk fills (alert on `pg_replication_slots` retained bytes, and set `max_slot_wal_keep_size`); schema changes break connectors; duplicates and reordering across partitions; deleting data (GDPR) must propagate to every derived store.

Cost of polyglot: each additional store is another system to operate, secure, back up, and reason about for failure. Add one only when a measured requirement cannot be met by the current store (Postgres with proper indexes, `tsvector`, JSONB, partitioning and materialized views goes surprisingly far).

## 9. Entity design under sharding (worked ERD)

The orders system used in the project, sharded by `user_id` so that a user's data is co-located. Keys that are shard-key-qualified are marked; the cross-shard references are the ones to design carefully.

```mermaid
erDiagram
    USERS ||--o{ ORDERS : places
    ORDERS ||--|{ ORDER_ITEMS : contains
    PRODUCTS ||--o{ ORDER_ITEMS : "referenced by"
    USERS {
        bigint id PK "shard key"
        text email UK "needs global lookup"
        text country
        timestamptz created_at
    }
    ORDERS {
        bigint id PK "embeds shard id"
        bigint user_id FK "shard key, immutable"
        text status
        bigint total_cents
        timestamptz created_at
    }
    ORDER_ITEMS {
        bigint order_id PK, FK
        int line_no PK
        bigint product_id "no FK across shards"
        int quantity
        bigint unit_price_cents "copied from product at purchase"
    }
    PRODUCTS {
        bigint id PK "replicated to every shard (reference data)"
        text sku UK
        bigint price_cents
    }
```

Design decisions and their trade-offs:

* `orders.user_id` is the shard key; `order_items` is co-located with its order, so "load an order" and "place an order" are single-shard transactions.
* `order_id` embeds the shard (or the lookup is `order_id -> user_id` in a small directory) so a support tool can fetch by order id without scatter.
* `products` is reference data: replicate the whole table to every shard (small, read-mostly, updated through a controlled pipeline). The foreign key from `order_items.product_id` cannot be enforced in the database across shards; enforce it in the application, or accept soft references. `unit_price_cents` is copied into the line at purchase time, which is correct domain modeling regardless of sharding (price history).
* Email uniqueness is a **global** constraint and cannot be enforced by per-shard unique indexes. Options: a lookup table sharded by `email` that is the arbiter (insert there first), or a single small non-sharded "identity" database. This is the canonical example of a constraint that sharding makes expensive.
* "Revenue by day across all users" is an analytic scan: send it to a CDC-fed columnar store, not a scatter-gather on OLTP shards.

## 10. Labs and project (details in `labs.md` and `project.md`)

All labs use the Compose stacks in `infra/compose/` and `sdm`; routers and scripts may be written in any language. Each lab has a falsifiable expectation and a "break it" step.

| Lab | Topic | Stack |
|---|---|---|
| 1 | Primary + 2 async replicas; inject lag with `sdm proxy` on the replication connection; demonstrate a read-your-writes violation; fix with a session LSN token | `postgres-replica.yml` |
| 2 | Failover under load; promote the most advanced replica; verify acknowledged data with `sdm util checksum`; measure RPO and RTO | `postgres-replica.yml` |
| 3 | Split brain via `sdm proxy` partition; add a fencing token and show the old primary rejected | `postgres-replica.yml` |
| 4 | Manual sharding over 4 Postgres instances; imbalance and keys moved per scheme with `sdm sim shard` | `postgres-shards.yml` |
| 5 | Redis Cluster slots, `MOVED`, primary kill, lost writes with and without `WAIT` | `redis-cluster.yml` |
| 6 | Cassandra tunable consistency: `ONE` vs `QUORUM` vs `ALL`, node down, hints and read repair; predict with `sdm sim replication` | `cassandra.yml` |
| 7 | MongoDB embedding vs referencing benchmark on the orders dataset | `mongo.yml` |
| 8 | Hot key: Zipf load on the sharded setup, observe the hot shard, apply salting, re-measure max/mean | `postgres-shards.yml` |

**Project.** Shard a 50-million-row orders system (`sdm gen orders --count 50m ...`) across 4 Postgres instances with a router of your choice (fixed slot map, shard key `user_id`, routing epoch, global email lookup), then reshard online to 6 shards under live `sdm load http` traffic. A write ledger of every acknowledged write is the oracle for "zero lost writes"; per-slot counts and `sdm util checksum` verify the copy. Deliver a consistency write-up mapping each user-facing operation (place order, my orders, support lookup by order id, change email, price update, revenue report, inventory decrement) to its required guarantee, routing and failure behavior, and fill the design-doc template.

## 11. Day-by-day plan (7 days, 1.5-3 hours each)

| Day | Focus | Read | Do |
|---|---|---|---|
| 1 | Replication fundamentals, lag and its anomalies | Sections 1-4.4 | `labs.md` Lab 1 (replicas, lag injection, RYW violation and fix); start `drills.md` replication-lag estimates |
| 2 | Failover, split brain, fencing, RPO/RTO | Section 4.5, 4.3 | Labs 2 and 3; compute RPO/RTO for each of your runs and record them |
| 3 | Multi-leader, leaderless, quorums, version vectors | Sections 4.6-4.8 | Compile and modify the quorum and version-vector programs (add a sloppy quorum); Lab 6 (Cassandra); `drills.md` quorum drills |
| 4 | Sharding strategies, shard keys, hot keys | Section 5.1-5.4 | Lab 4 (manual sharding and `sdm sim shard`) and Lab 8 (hot key); compile the ring and rendezvous code and change vnode counts |
| 5 | Resharding, cross-shard queries and transactions | Sections 5.5-5.6, 9 | Begin `project.md`: schema, router, load 50M rows, set up the write ledger |
| 6 | Consistency models, CAP/PACELC, NewSQL, NoSQL families and modeling | Sections 6-8 | Labs 5 and 7 (Redis Cluster, Mongo benchmark); `review.md` consistency questions |
| 7 | Project execution and write-up | Sections 9-10 | Finish the online reshard to 6 shards, run the acceptance checks, fill in the design doc (`templates/design-doc.md`) and the consistency write-up; do the interview prompts in `review.md` and the whiteboard redraws in `drills.md` |

Budget note: the 50M-row load and the reshard are the long-running parts; start the load before you do the day's reading. If your machine cannot hold 50M rows across six Postgres containers, scale to 10M and state the scaling in your design doc (all ratios still hold; absolute timings do not).

## 12. Anti-patterns and interview traps

* **Sharding too early.** Sharding to fix a missing index or an N+1 query pattern. Interviewers ask "have you exhausted vertical scaling, caching, replicas and query fixes?".
* **`hash(key) % N` as the placement function** for a cluster that will grow.
* **Shard key = timestamp or auto-increment** with range partitioning: a permanent hot tail.
* **"We use read replicas, so we scale writes."** Replicas scale reads only.
* **Treating a replica as a backup.** A `DROP TABLE` replicates in milliseconds. Backups (base backup plus WAL archive, with a tested restore and point-in-time recovery) are separate.
* **Claiming "CP" or "AP" for a whole database**, or "pick two of three". State the per-operation behavior during a partition.
* **"Quorum reads/writes give strong consistency."** Not linearizable (Section 4.7); sloppy quorums break the intersection property.
* **Failover without fencing**, or a two-node cluster with automatic failover and no witness.
* **Counting on timestamps from different machines** for ordering or LWW without bounding skew.
* **Distributed transactions as the default integration pattern**, or sagas with no compensation for the irreversible steps.
* **Dual writes to the database and a queue or index** with no outbox or CDC.
* **Interview trap: "just add more shards" for a hot key.** More shards do not help a single hot key; salt it, cache it, or split the entity.
* **Interview trap: promising exactly-once** across a database and a broker. The honest answer is at-least-once delivery plus idempotent processing.

## 13. Further reading

Books:

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): ch. 5 (replication), 6 (partitioning), 7 (transactions), 8 (trouble with distributed systems), 9 (consistency and consensus), 11 (stream processing and CDC).
* Alex Petrov, *Database Internals* (2019): Part II on distributed systems (failure detection, leader election, replication and consistency, anti-entropy, distributed transactions).
* Betsy Beyer et al. (eds.), *Site Reliability Engineering* (Google, 2016): chapters on managing critical state and on distributed consensus.
* Brendan Burns, *Designing Distributed Systems* (2018), for patterns around sharding and replicated services.
* Pat Helland, "Life Beyond Distributed Transactions: an Apostate's Opinion" (CIDR 2007).

Papers:

* Giuseppe DeCandia et al., "Dynamo: Amazon's Highly Available Key-value Store", SOSP 2007.
* Fay Chang et al., "Bigtable: A Distributed Storage System for Structured Data", OSDI 2006.
* Avinash Lakshman and Prashant Malik, "Cassandra: A Decentralized Structured Storage System", 2009.
* James C. Corbett et al., "Spanner: Google's Globally-Distributed Database", OSDI 2012.
* Diego Ongaro and John Ousterhout, "In Search of an Understandable Consensus Algorithm (Raft)", USENIX ATC 2014.
* Seth Gilbert and Nancy Lynch, "Brewer's Conjecture and the Feasibility of Consistent, Available, Partition-Tolerant Web Services", 2002; Eric Brewer, "CAP Twelve Years Later: How the 'Rules' Have Changed", IEEE Computer 2012; Daniel Abadi, "Consistency Tradeoffs in Modern Distributed Database System Design", IEEE Computer 2012; Martin Kleppmann, "A Critique of the CAP Theorem", 2015.
* Maurice Herlihy and Jeannette Wing, "Linearizability: A Correctness Condition for Concurrent Objects", 1990.
* Douglas Terry et al., "Session Guarantees for Weakly Consistent Replicated Data", 1994.
* Leslie Lamport, "Time, Clocks, and the Ordering of Events in a Distributed System", 1978.
* David Karger et al., "Consistent Hashing and Random Trees", STOC 1997; John Lamping and Eric Veach, "A Fast, Minimal Memory, Consistent Hash Algorithm", 2014.
* Marc Shapiro et al., "Conflict-free Replicated Data Types", 2011.
* Hector Garcia-Molina and Kenneth Salem, "Sagas", SIGMOD 1987.
* Jeffrey Dean and Luiz Barroso, "The Tail at Scale", CACM 2013.
* Hal Berenson et al., "A Critique of ANSI SQL Isolation Levels", SIGMOD 1995.
* Alexandre Verbitski et al., "Amazon Aurora: Design Considerations for High Throughput Cloud-Native Relational Databases", SIGMOD 2017.
* Daniel Peng and Frank Dabek, "Large-scale Incremental Processing Using Distributed Transactions and Notifications" (Percolator), OSDI 2010.

Documentation worth reading end to end: the PostgreSQL manual chapters on high availability, replication and logical replication; the Redis Cluster specification; the Cassandra, MongoDB and DynamoDB data-modeling guides; Jepsen analyses (jepsen.io) of the systems in this module, which are the best source of real failure behavior; and GitHub's post-incident analysis of 21 October 2018.
