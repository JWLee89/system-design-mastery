# Module 05 drills

Nineteen drills: estimation (E), reasoning and failure walkthroughs (W), and diagrams to redraw from memory (D).
Do each on paper before opening the answer. All arithmetic is shown; recompute it yourself and note where your
assumptions differ. Decimal units are used throughout (1 GB = 10^9 bytes, 1 MB = 10^6 bytes) unless a drill says otherwise.

---

## Drill 1 (E): How many read replicas?

An orders service peaks at 18,000 point reads/s and 1,200 writes/s. One Postgres node can serve at most 10,000 such point
reads/s (measured, Lab 1 style) and you refuse to run any node above 60% of that. The primary serves writes only.
(a) How many replicas for the peak? (b) How many if the service must keep meeting the 60% rule with one replica down?
(c) Does adding replicas help the 1,200 writes/s?

<details><summary>Answer</summary>

(a) Usable capacity per replica = 0.60 x 10,000 = 6,000 reads/s. Replicas = ceil(18,000 / 6,000) = ceil(3.0) = **3**.

(b) With one down, the remaining replicas must still carry 18,000 reads/s at no more than 6,000 each, so you need 3 survivors:
3 + 1 = **4 replicas**. Check with 3 replicas and one down: 18,000 / 2 = 9,000 per node = 90% utilization, far above 60%, and
queueing delay near 90% is large (see the hockey stick in Lab 1).

(c) No. Every replica replays every write, so writes are limited by the primary (WAL, fsync, locks). Replicas even add a little load to
the primary (WAL sending). More write capacity needs batching, a bigger node, or sharding.

Caveat to state: reads from replicas are stale by the replication lag; the 18,000 reads/s must tolerate that or be routed with an LSN token (Lab 2).
</details>

---

## Drill 2 (E): Replication lag after a burst

The primary normally generates 20 MB/s of WAL. A bulk update generates 120 MB/s for 30 s, then the load returns to 20 MB/s.
The standby can replay 55 MB/s (single process). (a) What is the replay backlog at the end of the burst? (b) What is the lag in
seconds at that moment? (c) How long after the burst ends does the standby catch up?

<details><summary>Answer</summary>

(a) During the burst, backlog grows at 120 - 55 = 65 MB/s for 30 s: 65 x 30 = **1,950 MB** (1.95 GB).

(b) Time to replay the backlog at the replay rate: 1,950 / 55 = **35.45 s** of lag at the end of the burst (a reader on the standby sees data about 35 s old).

(c) After the burst, arrival is 20 MB/s and replay is 55 MB/s, so the backlog drains at 35 MB/s: 1,950 / 35 = **55.7 s**. Total
time in which the standby was more than a second behind is therefore about 30 + 56 = 86 s.

Lessons: (1) lag is not "a few ms"; a write burst creates tens of seconds. (2) Any "read from replica after write" guard needs a fallback to the primary, which
then sees extra load exactly during the burst. (3) Single-process replay is the ceiling: 55 MB/s here, so a primary that can write more than that on a sustained basis can never be followed.
</details>

---

## Drill 3 (E): RPO and RTO of a lease-based failover

A manager keeps the leader key in a consensus store with a 30 s TTL; the leader renews every 10 s. After the TTL expires a replica
is promoted in about 4 s (new timeline), the proxy is repointed in 1 s, and application connection pools reconnect in 5 s. The
service commits 2,000 transactions/s with asynchronous replication, replication lag at failure time 150 ms. Compute (a) detection time
range, (b) RTO range with a proxy, (c) RTO if clients resolve the primary by DNS with a 30 s TTL and cache it fully, (d) RPO in transactions,
(e) RPO if the lag at failure were 2 s, and with `ANY 1` synchronous quorum.

<details><summary>Answer</summary>

(a) The key was last renewed between 0 and 10 s before the crash, and it expires 30 s after the last renewal. So it expires 30 - 10 = **20 s** to **30 s** after the crash.

(b) Detection 20-30 s + promotion 4 s + proxy 1 s + reconnect 5 s = **30-40 s** RTO.

(c) DNS adds anywhere from 0 to 30 s to the clients that resolved just before the update: **30-70 s**.

(d) Lost = rate x lag = 2,000 x 0.15 = **300 transactions** (about 0.15 s of writes). Those were acknowledged to clients and are gone from the new history.

(e) Lag 2 s: 2,000 x 2 = **4,000 transactions**. With a synchronous quorum (`ANY 1`) of standbys and promoting a member of the acknowledging set: **0**, at the cost of one round trip per commit and of write availability when no standby is reachable.

Note: the failure could also occur just after a renewal, which is the 30 s worst case; the RTO is a range, not a point. Quote the worst case in the SLA.
</details>

---

## Drill 4 (E): Quorum arithmetic

For each configuration compute whether reads and writes overlap, the probability that a read immediately after a write (before background propagation) misses it for random replica subsets,
`P = C(N - W, R) / C(N, R)`, and how many node failures reads and writes tolerate: (a) N=3, W=2, R=2; (b) N=3, W=1, R=1; (c) N=5, W=2, R=2; (d) N=5, W=2, R=3; (e) N=5, W=3, R=3. (f) Aurora-style N=6, W=4, R=3: what is lost with one AZ (2 nodes) down, and with an AZ plus one more node?

<details><summary>Answer</summary>

| Config | W+R vs N | P(stale) | Writes tolerate | Reads tolerate |
|---|---|---|---|---|
| (a) 3,2,2 | 4 > 3 overlap | C(1,2)/C(3,2) = 0 | 1 down | 1 down |
| (b) 3,1,1 | 2 <= 3 | C(2,1)/C(3,1) = 2/3 = 0.667 | 2 down | 2 down |
| (c) 5,2,2 | 4 <= 5 | C(3,2)/C(5,2) = 3/10 = 0.30 | 3 down | 3 down |
| (d) 5,2,3 | 5 <= 5 (not strictly greater) | C(3,3)/C(5,3) = 1/10 = 0.10 | 3 down | 2 down |
| (e) 5,3,3 | 6 > 5 overlap | C(2,3)/C(5,3) = 0 | 2 down | 2 down |

Tolerated failures: writes need W live nodes, so N - W can fail; reads need R live nodes, so N - R can fail.

(f) W=4, R=3, N=6: W+R = 7 > 6 and 2W = 8 > 6 (two writes cannot both succeed on disjoint sets). One AZ down (2 nodes): 4 remain, so writes (need 4) and reads (need 3) both work. AZ plus one more node: 3 remain, so reads work (need 3) but writes (need 4) are unavailable: the volume goes read-only.

Remember: even with W+R>N this is not linearizability (README 4.7): a read that overlaps a write, sloppy quorums, and clock-skewed LWW can all return stale or non-monotonic results.
</details>

---

## Drill 5 (E): How much data moves when you add shards?

A table of 50,000,000 rows is spread over 4 shards. (a) With `hash(key) mod N`, what fraction and how many rows move going from 4 to 5 shards, and from 4 to 6? (b) From 4 to 8? (c) With 4,096 fixed slots assigned evenly, going from 4 to 6 shards, how many slots and rows move, minimum? (d) With ideal consistent hashing, 4 to 5?

<details><summary>Answer</summary>

(a) A key stays only if `x mod 4 == x mod 5`. Over one period of 20 residues, that holds for residues 0, 1, 2, 3 only: 4/20 stay, so **80%** move: 40,000,000 rows. For 4 to 6, the period is 12: `x mod 4 == x mod 6` for residues 0-3: 4/12 stay, **66.7%** move: **33,333,333** rows.

(b) 4 to 8: a key stays iff `x mod 8 < 4` (then `x mod 8 == x mod 4`): 4/8 stay, **50%** move: 25,000,000 rows. Doubling is the best case for mod placement and still moves half.

(c) 4,096 / 6 = 682.67, so the final layout is four shards with 683 slots and two with 682 (4 x 683 + 2 x 682 = 2,732 + 1,364 = 4,096). Each old shard held 1,024 and keeps 683, giving up 341: 4 x 341 = **1,364 slots**, which is 1,364 / 4,096 = 33.3% of the data = **16,666,667 rows** (uniform load). This is half of what mod moves.

(d) Ideal consistent hashing, 4 to 5: the new node takes 1/5 of the keys: **20%** = 10,000,000 rows (real rings with 128-256 vnodes land within a couple of points of it, e.g. 19-22%).

Takeaway: the number of rows moved decides how long resharding takes and how large the stream backlog is; fixed slots (or consistent hashing) are the minimum, mod placement is a full migration.
</details>

---

## Drill 6 (E): Tail latency of scatter-gather

A query fans out to F shards and waits for all. Each shard answers within its own p99 latency L with probability 0.99, independently. (a) Probability that the whole request exceeds L for F = 4, 6, 10, 100? (b) What per-shard percentile must be below your target for the overall p99 to be below it at F = 10? At F = 100?

<details><summary>Answer</summary>

(a) P(at least one slow) = 1 - 0.99^F.
* F=4: 1 - 0.9606 = **3.94%**
* F=6: 1 - 0.9415 = **5.85%**
* F=10: 1 - 0.9044 = **9.56%**
* F=100: 1 - 0.3660 = **63.4%**

At F=100 the "p99 of a shard" is exceeded by most requests: a single shard's p99 has become your median-ish latency.

(b) Need q^F = 0.99, so q = 0.99^(1/F). F=10: 0.99^(0.1) = 0.998995, i.e. you need each shard's **p99.9** (99.9%) under the target. F=100: 0.99^(0.01) = 0.999900, i.e. each shard's **p99.99**.

Mitigations: keep hot-path queries single-shard (include the shard key), hedged requests after a p95 delay, tight per-shard timeouts with partial results where the product allows, and move scatter queries to a separate analytic store.
</details>

---

## Drill 7 (E): One hot key and more shards

Traffic is Zipf with exponent 1 over 1,000,000 keys at 100,000 requests/s total. The harmonic number H(1,000,000) is about 14.39. (a) What is the request rate of the hottest key? (b) With hash placement over 4 shards, what is the approximate load on the hottest shard and max/mean? (c) Same for 16 shards. (d) What happens with 64 shards? (e) After salting the hot key into 8 sub-keys on 8 distinct shards (16 shards total), what is the hottest shard's load from this key?

<details><summary>Answer</summary>

(a) Share of rank 1 is 1 / 14.39 = 6.95%, so **6,948 req/s**.

(b) The shard owning that key carries at least the key plus its fair share of the rest: 6,948 + (100,000 - 6,948) / 4 = 6,948 + 23,263 = **30,211 req/s**. Mean is 25,000, so max/mean = **1.21**.

(c) 16 shards: 6,948 + 93,052 / 16 = 6,948 + 5,816 = **12,764 req/s**; mean 6,250; max/mean = **2.04**.

(d) 64 shards: 6,948 + 93,052 / 64 = 6,948 + 1,454 = 8,402; mean 1,562.5; max/mean = **5.38**.

Adding shards makes the imbalance worse in relative terms, because the hot key's rate is a constant floor on one shard, while the mean falls as 1/N. In absolute terms the hot shard never drops below 6,948 req/s.

(e) 6,948 / 8 = **868.5 req/s** per sub-key shard, so the hot key contributes under 14% of what it did on 16 shards; the new max is then determined by the next-hottest keys (rank 2 is 3,474 req/s, rank 3 is 2,316 req/s) and the base load. Cost: every read of that key becomes 8 reads plus a merge.
</details>

---

## Drill 8 (E): Backfill time and stream backlog

You move 1/3 of 50,000,000 orders to new shards. The bulk copy is throttled to 20,000 rows/s to protect user latency. The system takes 300 writes/s on orders (200 creates, 100 updates) spread uniformly over slots. The target applies stream changes at 5,000 events/s. (a) Rows to copy and copy duration. (b) Stream events that accumulate during the copy. (c) Time to drain after the copy finishes. (d) If the stream lag at the start of a freeze is 2 s, how many events must be applied before cutover can proceed, and about how long does that take?

<details><summary>Answer</summary>

(a) 50,000,000 / 3 = 16,666,667 rows. At 20,000 rows/s: 833.3 s = **13.9 minutes**.

(b) Only changes to moving slots matter: 300 x 1/3 = 100 events/s. During the copy: 100 x 833.3 = **83,333 events**.

(c) The target applies 5,000/s while 100/s still arrive, so the net drain rate is 4,900/s: 83,333 / 4,900 = **17.0 s** (a few more seconds to reach lag under 1 s).

(d) Lag 2 s at the freeze moment means 2 x 100 = **200 events** outstanding, plus the writes that commit after the freeze begins are rejected (zero). Applying 200 events at 5,000/s takes **0.04 s**; the real freeze is dominated by verification and the metadata flip, not by the stream, which is why cutover freezes of hundreds of milliseconds to a couple of seconds are realistic.

If the target could apply only 80 events/s (less than the 100/s arrival rate), the lag would grow without bound and the cutover would never be reached: size the target for at least 2x the steady event rate.
</details>

---

## Drill 9 (E): Synchronous replication and Little's law

A primary uses a local WAL fsync of 0.5 ms. It requires one standby acknowledgement (`synchronous_commit = on`, one synchronous standby). The standby is 80 ms RTT away and its fsync takes 0.5 ms. (a) Per-commit latency (local fsync and the standby proceed in parallel)? (b) Maximum commits/s for one session? (c) How many concurrent sessions are needed for 3,000 commits/s, by Little's law? (d) Same questions for a standby in the same availability zone with 0.8 ms RTT.

<details><summary>Answer</summary>

(a) Local flush 0.5 ms overlaps the remote path of 80 ms (one RTT includes sending the WAL and receiving the acknowledgement) plus 0.5 ms standby fsync: latency = max(0.5, 80.5) = **80.5 ms**.

(b) One session commits serially: 1 / 0.0805 = **12.4 commits/s**.

(c) L = lambda x W = 3,000 x 0.0805 = 241.5, so **242 sessions** (and the pool, memory and lock hold times that go with them). During those 80 ms the transaction holds its row locks; hot rows serialize at about 12 updates/s each.

(d) Latency = max(0.5, 0.8 + 0.5) = **1.3 ms**; one session: 769 commits/s; 3,000 commits/s needs 3,000 x 0.0013 = **3.9, so 4 sessions**.

Takeaway: cross-region synchronous replication is feasible only with high concurrency and no hot rows; same-AZ or cross-AZ standbys are cheap.
</details>

---

## Drill 10 (E): The stalled replication slot

A logical replication consumer stops. The primary writes 15 MB/s of WAL. Free disk for WAL is 120 GB. (a) How long until the disk fills? (b) With `max_slot_wal_keep_size = 50GB`, when is the slot invalidated and what does the consumer have to do afterwards? (c) What alert thresholds would you set?

<details><summary>Answer</summary>

(a) 120,000 MB / 15 MB/s = 8,000 s = **2 h 13 min 20 s**. After that the primary panics or stops accepting writes: a stalled consumer has become a primary outage.

(b) 50,000 MB / 15 = 3,333 s = **55.6 min** (the invalidation happens at the next checkpoint after the retained WAL exceeds the cap). The slot's `wal_status` becomes `lost`; the consumer cannot resume and must be rebuilt from a new snapshot (full copy), which is the cost of the bound.

(c) Page on retained bytes per slot (for example above 10 GB, or above 25% of the cap), on slot `active = false` for more than 5 minutes, and on disk free below 20% for the WAL volume. The time to disk exhaustion (free bytes / WAL rate) is the most useful single signal: alert at under 2 hours.
</details>

---

## Drill 11 (E): Partition sizing in a wide-column store

A fleet sends 50 readings/s per device, each reading stored as one row of 200 bytes with 3 regular columns. Guidelines you want to respect: partitions under about 100 MB and about 100,000 cells. (a) Size of a partition if the partition key is `device_id` alone, after one day. (b) With hourly buckets? (c) With 10-minute buckets? (d) How many partitions does "last hour for one device" touch in (c)?

<details><summary>Answer</summary>

Rows per second: 50.

(a) Per day: 50 x 86,400 = 4,320,000 rows; 4,320,000 x 200 B = **864 MB** and 12.96M cells: nearly 9x the size guideline after one day and growing forever. Unbounded partitions are the canonical wide-column mistake.

(b) Hourly: 50 x 3,600 = 180,000 rows = **36 MB**, but 540,000 cells (5.4x the cell guideline).

(c) 10-minute: 50 x 600 = **30,000 rows = 6 MB** and 90,000 cells, both under the guidelines. Partition key `(device_id, bucket_10min)`, clustering key `ts`.

(d) 60 / 10 = **6 partitions** (7 if the hour straddles a bucket boundary). That is the cost: a query for a window must enumerate buckets. Choose the bucket from the query window and the size bound together.
</details>

---

## Drill 12 (W): Walkthrough, the stale router

Router R2 never received the routing-epoch change (epoch 1 to 2) that moved slot 512 from shard 1 to shard 5, because its refresh thread died. A user whose slot is 512 places an order through R2 five seconds after cutover. Describe what happens (a) without epoch fencing in the shards, (b) with fencing, and say what evidence you would look for in each case, and how this relates to Raft terms.

<details><summary>Answer</summary>

(a) R2 uses its old map (slot 512 owned by shard 1) and inserts the order into shard 1. The insert succeeds, the router acknowledges (and records the acknowledgement in the ledger). Shard 1 is no longer the owner, so no reader looks there, the user's next "my orders" request goes to shard 5 and does not show the order, and when cleanup deletes the moved slot from shard 1 the row is deleted: an **acknowledged write is lost**. Evidence: ledger id not found on any shard (A4 fails), order present in shard 1 but `user_id % 4096` not in shard 1's slots (A2 reports foreign rows).

(b) With fencing the write transaction on shard 1 reads its fence row for slot 512, sees `frozen = true` (or `min_epoch` greater than R2's epoch 1), and aborts. R2 returns 503 (or refreshes its map and retries once). Evidence: `router_fenced_rejections_total` increments on R2, no ledger line for this write.

Relation to Raft: the routing epoch plays the role of a term. The authority to write is verified by the resource being written, not asserted by the writer; the same idea as a fencing token on a lock. The check must happen inside the write transaction so that a freeze waits for in-flight writes.
</details>

---

## Drill 13 (W): Two nodes, automatic failover, a partition

A two-node Postgres cluster (A primary, B standby) runs a script on each node that pings the peer every second and promotes itself (B) or keeps going (A) after 3 failed pings. The network between them is cut for 40 s but both nodes can still reach their clients. Describe what each side does, what the clients see, what happens when the network heals, and the smallest change that makes this safe.

<details><summary>Answer</summary>

* After 3 s B sees A as dead and promotes itself (new timeline). A also sees B as dead, but a primary has nothing to do, so it keeps accepting writes. Both are writable, clients that reach A write to A and clients that reach B write to B (depending on how clients are routed, a VIP or DNS update may send everyone to B, while some still use A through cached connections).
* Both sides acknowledge writes. Over 40 s at, say, 500 writes/s each, there are about 20,000 acknowledged writes on each side, mutually inconsistent (for example the same unique key claimed by two users, counters diverged).
* When the network heals nothing reconciles automatically: replication can't resume because the timelines diverged. One history has to be discarded: either rewound with `pg_rewind` (needs data checksums or `wal_log_hints`) or re-cloned. Whichever is discarded, its acknowledged writes (up to about 20,000) are lost or must be merged by hand.
* The smallest safe change: add a third voter (witness or consensus store such as etcd), keep the leader key as a lease, make the old primary demote itself or stop accepting writes when it cannot renew the lease (and fence at the resource for pauses longer than the lease). With three voters the minority side (one node) loses the vote and stops serving writes; the majority side (two voters) promotes the standby. You gave up availability on the minority side to preserve consistency: the CP side of the CAP trade.
</details>

---

## Drill 14 (W): Two-phase commit, a crashed coordinator, and availability

(a) A transaction spans 5 shards with two-phase commit. Each shard is up 99.9% of the time, independently. What is the availability of the transaction path at best? Compare with a single-shard transaction. (b) The coordinator crashes after all 5 participants voted yes and before sending the commit decision. What state are the participants in, what do they hold, and what unblocks them? (c) Name the two alternatives from the lesson that avoid this and when each is appropriate.

<details><summary>Answer</summary>

(a) All 5 must be up: 0.999^5 = **0.99501**, i.e. 99.50% (about 43.7 hours of unavailability per year, versus 8.76 hours at 99.9%). Two shards: 0.999^2 = 0.998001 = 99.80%. A single-shard transaction needs one shard: 99.9%. Each participant added multiplies in another failure probability (and its latency tail).

(b) Participants are **in doubt**: prepared (in Postgres, `PREPARE TRANSACTION` has been executed and the transaction survives restarts), holding their locks and, in Postgres, blocking vacuum from removing rows visible to the prepared transaction, with no right to commit or abort unilaterally. They stay blocked until the coordinator recovers and re-sends the decision, or an operator resolves each transaction by hand with `COMMIT PREPARED` or `ROLLBACK PREPARED` after checking the coordinator's log. This is the blocking problem of 2PC; consensus-replicated coordinators (Spanner, CockroachDB) remove the single point of failure.

(c) (1) Model the operation inside one shard (co-locate by shard key: the best option). (2) Sagas with compensations and idempotent steps, or an outbox with idempotent consumers, when an operation really spans entities: accept intermediate visible states and eventual consistency.
</details>

---

## Drill 15 (D): Draw from memory: the failover sequence

On a blank page, draw the sequence diagram of an automatic failover with a consensus-store-backed manager, from the instant the primary becomes unreachable until clients write to the new primary, including how the old primary is prevented from accepting writes. Then compare with the answer.

<details><summary>Answer</summary>

```mermaid
sequenceDiagram
    participant C as Clients
    participant P as Old primary
    participant M as Manager (3 voters, consensus store)
    participant R1 as Replica 1 (LSN 100)
    participant R2 as Replica 2 (LSN 97)
    P-xM: heartbeat stops (crash or partition)
    Note over M: leader lease (TTL 30 s) expires
    M->>R1: promote: highest replayed LSN wins
    M->>M: write new leader key, epoch + 1
    R1->>R1: pg_promote, new timeline, read-write
    M->>R2: repoint to R1
    M->>C: update proxy / VIP / DNS
    C->>R1: writes accepted (RTO ends here)
    Note over P: Fence: STONITH, or lease lost so P demotes itself, or resource rejects stale epoch
    P->>M: later: rejoin as replica (pg_rewind or re-clone), discard divergent tail
```

Elements that must be on your drawing: a failure detector with a timeout (the source of the 20-30 s), a decision made by a majority (not by one node), promotion of the replica with the highest replayed position, a new epoch or timeline, redirection of clients, a fencing mechanism for the old primary, and the rejoin step that throws away any unreplicated tail (the RPO). Annotate the RPO (lag at failure) and RTO (detect + promote + redirect + reconnect).
</details>

---

## Drill 16 (D): Draw from memory: online resharding

Draw the state machine of an online reshard (from steady state through cleanup) and, next to it, the order of operations of one batch cutover, marking the point where the router's routing epoch is incremented and what the shard does with a stale epoch.

<details><summary>Answer</summary>

```mermaid
stateDiagram-v2
    [*] --> Steady: routing v1 (4 shards)
    Steady --> Snapshot: create targets, create slot, export snapshot
    Snapshot --> CatchUp: bulk copy rows (throttled by latency SLO)
    CatchUp --> CatchUp: apply ordered change stream
    CatchUp --> Verify: lag below threshold
    Verify --> CatchUp: mismatch, repair
    Verify --> Cutover: per-slot count + xor + sum match
    Cutover --> Soak: epoch+1, reverse stream running
    Soak --> Cutover: rollback (epoch+1 again)
    Soak --> Cleanup: soak elapsed, no rollback
    Cleanup --> [*]: batched deletes on sources
```

One batch cutover, in order:

1. Freeze the batch's slots on the source (fence row `frozen = true`; in-flight writers finish first).
2. Wait for the change stream to apply everything up to the freeze position (lag reaches 0).
3. Verify the batch (count + XOR hash + SUM hash per slot) between source and target.
4. In one metadata transaction: assign slots to the target and **increment the routing epoch** (this is the commit point).
5. Set `min_epoch` and unfreeze on the target, leave the source frozen with the new `min_epoch`.
6. Start the reverse stream (target to source) for the soak period so rollback loses nothing.

A router with the old epoch that writes to the source is rejected by the source's fence (frozen or epoch too low) and must refresh its map. Reads of the batch are served by the source until the new map is seen.
</details>

---

## Drill 17 (W): Map operations to guarantees

For an orders system sharded by `user_id` (README section 9), state for each operation the weakest guarantee that is still correct, the mechanism that gives it, and how it behaves during a shard failover:
(1) place an order, (2) "my orders" page right after placing one, (3) support lookup by order id, (4) change email (globally unique), (5) product price update, (6) revenue report, (7) decrement inventory (never negative).

<details><summary>Answer</summary>

| Operation | Required guarantee | Mechanism | During failover of the owning shard |
|---|---|---|---|
| 1 Place order | Durable, atomic, single-shard (serializable or read committed with a unique id); linearizable per order | Single-shard transaction on the owner primary; idempotency key from the client (retry-safe) | Writes for that shard's slots fail (503) until a replica is promoted; with async replication the unreplicated tail may be lost (RPO > 0): use synchronous quorum if "no lost orders" is a requirement |
| 2 "My orders" after placing | Read-your-writes for the owner (monotonic reads helpful) | Read from the owner primary, or from a replica guarded by an LSN token with fallback to the primary | Falls back to the new primary after promotion; a replica behind the token is skipped |
| 3 Support lookup by order id | Eventual is acceptable (support agent, seconds-old data is fine) unless it feeds a decision | Scatter-gather to all shards or a global id-to-shard index (async, eventually consistent) | Fails or degrades for the failed shard; the tool must say "shard N unavailable" instead of "not found" |
| 4 Change email | Linearizable uniqueness (check-then-act across users) | `email_lookup` table in a single database with a unique constraint; insert new row first, update user, delete old; reaper for orphans | Needs that one database: it is a single point of failure and must be replicated synchronously; operation fails closed when unavailable |
| 5 Price update | Per-product ordering at least; readers may see old price for a bounded time (eventual, with a staleness bound) but **an order must copy the price at purchase time** | Update the source of truth, propagate to every shard's reference table through a change stream; line items store `unit_price_cents` | A shard that misses an update is stale until it catches up; orders placed meanwhile use its price: record the price version on the order |
| 6 Revenue report | Eventual / snapshot at some point in time; exactness not required to the second | CDC to a columnar store, or scatter-gather of partial sums (sum of sums) | Missing shard means an incomplete report: return a partial flag, never silently drop it |
| 7 Decrement inventory | Linearizable per product (check-then-act on a counter); serializable or an atomic conditional update | Single authority per product: `UPDATE ... SET stock = stock - 1 WHERE id = ? AND stock >= 1`; shard inventory by product with the same transaction, or reserve-then-confirm saga across shards | During failover the product's shard is unavailable for decrements: fail the order (or oversell if you chose an eventually consistent counter and accept compensation) |

Pattern: most operations need only per-entity guarantees; the three that need cross-entity or global agreement (4, 7, and the uniqueness part of 1) are the ones that determine your architecture's single points of coordination.
</details>

---

## Drill 18 (W): Redis Cluster slots and a lost write

(a) How many hash slots does each primary own in a 3-primary Redis Cluster, and what slot ranges are typical? (b) A client writes `SET cart:42 x` and gets `OK`; the primary crashes 100 ms later and the replica takes over after 6 s. Can the write be lost? Why? (c) What does `WAIT 1 50` return, and what does it guarantee? (d) How do you make `MSET {u42}:cart a {u42}:profile b` work, and what is the risk?

<details><summary>Answer</summary>

(a) 16,384 slots / 3 = 5,461.33, so **5,461, 5,462 and 5,461** slots: 0-5460, 5461-10922, 10923-16383 (sum 16,384). Slot = CRC16(key) mod 16,384.

(b) **Yes.** Replication is asynchronous: the primary acknowledges after executing locally and replicates in the background. If it crashes before the replica received the command, the replica is promoted without it. In the paused-replica experiment of Lab 9 every acknowledged write made during the pause is lost.

(c) `WAIT numreplicas timeout_ms` blocks until that many replicas have acknowledged the **client connection's previous writes** or the timeout passes, and returns the number that did. `WAIT 1 50` returning 1 means at least one replica has the write; returning 0 means no one confirmed within 50 ms (the write may still replicate). It reduces the loss window but is not consensus: the acknowledging replica can itself fail before promotion or lose the election to a different replica.

(d) Without a tag, keys hash independently and the multi-key command fails with `CROSSSLOT`. With hash tags only the substring in braces is hashed, so both keys map to the same slot as `u42`, which makes the command legal. Risk: if many keys share a tag (a tenant with millions of keys) that slot, and its single primary, becomes a hot spot that no resharding can split; keep the tag unit small (one user).
</details>

---

## Drill 19 (W): Dual write versus outbox

An order service commits the order in Postgres and then publishes `OrderPlaced` to a broker in the same request handler. (a) List three concrete failure sequences that leave the two systems inconsistent. (b) Show the transactional-outbox design and which guarantee it gives. (c) What must consumers do? (d) What failure mode does a CDC relay add that you must alert on?

<details><summary>Answer</summary>

(a) (1) The process crashes after the commit and before the publish: the order exists, the event never does. (2) The publish succeeds and the commit then fails (or the publish happens first): an event for an order that does not exist. (3) Two concurrent updates to the same order commit in one order and publish in the other: the consumer ends with the older state forever. (A fourth: a timeout on publish with an unknown outcome, so a retry duplicates the event.) None produces an error that anyone sees.

(b) In one local transaction: `INSERT INTO orders ...; INSERT INTO outbox(event_id, aggregate_id, type, payload) ...;` commit. A relay (a poller, or CDC reading the WAL via a replication slot) publishes outbox rows to the broker and marks or deletes them. Atomicity of the state change and the event record is guaranteed by the local transaction; delivery from outbox to broker is **at least once**, in commit order per aggregate if the relay preserves it.

(c) Be idempotent: dedupe by `event_id` or by aggregate version (apply only if `version = last + 1` or ignore if less), because duplicates and retries are normal. Exactly-once is not available end to end; at-least-once plus idempotent processing yields effectively-once.

(d) A stalled relay pins its replication slot and WAL accumulates until the disk fills (Drill 10); alert on retained WAL per slot and on relay lag. Also alert on the age of the oldest unpublished outbox row.
</details>
