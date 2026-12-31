# Module 05 review: self-check questions and interview prompts

Answer each question out loud or on paper before opening the answer. Then do the four interview prompts with a timer and
score yourself with the rubric at the end.

## Part 1: Self-check questions (22)

### Q1. What does adding read replicas scale, and what does it not?
<details><summary>Answer</summary>

It scales read throughput and adds availability (a candidate for promotion) and locality. It does not scale writes (every replica
replays every write), storage (each replica holds a full copy), or the size of the largest transaction. Replicas also add lag, so
reads become eventually consistent unless you add session guarantees.
</details>

### Q2. Name the three replica-read anomalies, define each in one line, and give one mitigation each.
<details><summary>Answer</summary>

* **Read-your-writes violation:** you do not see your own write. Mitigation: read your own data from the primary for a window longer than p99 lag, or carry the LSN/GTID of your last write and read only from a replica that has replayed past it (fallback to the primary).
* **Monotonic-reads violation:** a later read returns older data than an earlier read (different replicas, different lag). Mitigation: pin a session to one replica, or carry a high-water-mark position and refuse replicas behind it.
* **Consistent-prefix violation:** causally ordered writes are seen out of order (answer before question), typical when different partitions replicate independently. Mitigation: keep causally related data in one partition, or carry causal metadata.
</details>

### Q3. A system uses synchronous replication to one standby. Why can a failover still lose acknowledged data?
<details><summary>Answer</summary>

A commit acknowledged by set S of nodes is safe only if you promote a member of S. If the leader and the synchronous standby fail together, or an operator or tool promotes a different (asynchronous) replica, the acknowledged tail is missing. Also, with timeouts or a standby failure some systems silently degrade to asynchronous (MySQL semi-sync does after a timeout; Postgres will block writes instead unless you clear `synchronous_standby_names`). Quorum-based or consensus systems avoid this by requiring a majority to both commit and elect.
</details>

### Q4. Rank Postgres `synchronous_commit` settings `off`, `local`, `remote_write`, `on`, `remote_apply` by durability and by what the standby has done when the client gets its acknowledgement.
<details><summary>Answer</summary>

Increasing guarantee and latency: `off` (acknowledged before the local WAL flush; a crash can lose the last fraction of a second but cannot corrupt), `local` (local flush only), `remote_write` (standby received the WAL and handed it to its OS), `on` (standby flushed it to disk; the default when synchronous standbys are configured), `remote_apply` (standby has replayed it, so a read on that standby sees the write). Only `remote_apply` gives read-your-writes on that standby; `on` gives durability (RPO 0 for the promoted standby).
</details>

### Q5. Why is `hash(key) mod N` a poor placement function, and what are two better ones?
<details><summary>Answer</summary>

Changing N changes the owner of most keys: going from N to N+1 moves a fraction N/(N+1) (80% for 4 to 5), and 4 to 6 moves 2/3. Better: fixed slots (hash to many slots, e.g. 4,096 or Redis's 16,384, then a slot-to-node map: moves whole slots, near-minimum movement, needs a directory) and consistent hashing with virtual nodes (about 1/(N+1) of keys move; rendezvous and jump hash are also minimal).
</details>

### Q6. Why do rings need virtual nodes, and what does increasing them cost?
<details><summary>Answer</summary>

With one point per node, arc lengths vary exponentially, so the largest node owns about ln N times the mean and a failed node dumps its load on one neighbor. With V vnodes per node the imbalance falls roughly as 1/sqrt(V) (100-256 gives a few percent) and a failure's load is spread over many nodes. The cost is more metadata, more ranges to track and repair, and more complex streaming on topology changes.
</details>

### Q7. State four properties of a good shard key and apply them to an orders table.
<details><summary>Answer</summary>

Query isolation (95%+ of hot-path queries and all multi-row transactions include it), high cardinality with no value carrying a large share of traffic, immutability, and non-monotonic or deliberately range-designed placement; plus co-location of related entities. For orders, `user_id` makes "my orders", placing an order and its items single-shard; the costs are lookup by order id (needs a directory, an embedded shard hint or a scatter), global email uniqueness (needs a lookup table), skew from heavy buyers, and a stuck key if a user ever needs to move.
</details>

### Q8. Compare local and global secondary indexes in a sharded system.
<details><summary>Answer</summary>

Local (document-partitioned): each shard indexes its own rows; writes are single-shard and consistent with the row; reads by the indexed attribute must scatter to all shards, so tail latency suffers (probability that a request is slower than the per-shard p99 is 1 - 0.99^F). Global (term-partitioned): the index is itself partitioned by indexed value; an equality read touches one shard; a write touches the data shard and the index shard (a distributed write, usually asynchronous, so the index is eventually consistent). A lookup table maintained by the application (email to user id) is the hand-built global index.
</details>

### Q9. Why does R + W > N not give linearizability? Give two counter-examples.
<details><summary>Answer</summary>

It guarantees that a read quorum and the latest completed write quorum intersect, but not a single real-time order. (1) A write that fails after reaching fewer than W replicas is not rolled back: readers may or may not see it, flip-flopping. (2) During an in-flight write, reader 1 reads from the replica that has the new value, and reader 2 (starting after reader 1 returned) reads two replicas without it: a real-time violation. Others: sloppy quorums, LWW with clock skew, restoring a node from an old backup. The fix for (2) is read repair before returning (ABD style) or a consensus-based operation (Cassandra's lightweight transactions).
</details>

### Q10. What do sloppy quorums and hinted handoff buy and cost?
<details><summary>Answer</summary>

They keep writes available when some of the N home replicas are unreachable: the write goes to other healthy nodes, which store a hint and forward it when the home node returns. Cost: the acknowledgements may not be on any node a later read quorum contacts, so R + W > N no longer guarantees the read sees the write; hints are bounded in time and volume, so a long outage needs repair (anti-entropy) to converge.
</details>

### Q11. State CAP correctly and say why "Cassandra is AP" or "Postgres is CP" is an incomplete claim.
<details><summary>Answer</summary>

When a network partition occurs, a replicated system must choose between refusing some requests (preserving linearizability) and answering with possibly stale or divergent data (staying available). Outside partitions CAP says nothing. The choice is per operation and configuration: Cassandra at `QUORUM` or via lightweight transactions refuses requests it cannot get quorum for, at `ONE` it answers; MongoDB with `w: majority` versus `w: 1`; a Postgres cluster depends on its synchronous settings and failover manager. CAP's C is linearizability (not ACID's C), CAP's A is that every non-failed node responds (much stronger than an SLA), and CAP ignores latency.
</details>

### Q12. What does PACELC add?
<details><summary>Answer</summary>

If there is a Partition, choose Availability or Consistency; Else (normal operation), choose Latency or Consistency. It captures that replicating synchronously costs round trips even when nothing is broken. Typical defaults: Dynamo/Cassandra PA/EL, Spanner and CockroachDB PC/EC, MongoDB often described as PA/EC; configuration changes the label.
</details>

### Q13. Distinguish linearizability, serializability and strict serializability. Which applies to a single Postgres primary?
<details><summary>Answer</summary>

Linearizability is about single objects (a register) and real-time order: each operation appears to take effect atomically between its invocation and response. Serializability is about multi-object transactions: the outcome equals some serial order, with no real-time requirement. Strict serializability is both. A single Postgres primary at `SERIALIZABLE` gives serializable transactions (via SSI) and, because there is one node, behaves as strictly serializable for committed transactions; reads from asynchronous replicas are none of these.
</details>

### Q14. What is write skew, which isolation level allows it in Postgres, and how do you prevent it?
<details><summary>Answer</summary>

Two transactions read an overlapping set, each updates a different row based on what it read, and together they violate an invariant (two doctors both go off call). Snapshot isolation (`REPEATABLE READ` in Postgres) allows it. Prevent with `SERIALIZABLE` (SSI aborts one transaction with SQLSTATE 40001; you must retry), or by locking the rows that define the invariant (`SELECT ... FOR UPDATE` on all of them, or a dedicated lock row), or by enforcing the invariant with a constraint that covers both rows.
</details>

### Q15. What is a fencing token, and why is a lease with a timeout not enough?
<details><summary>Answer</summary>

A monotonically increasing number issued with each lease or leadership grant, which the protected resource checks: it rejects any request with a token lower than the highest it has seen. A lease alone is not enough because a leader can be paused (GC, VM freeze, network stall) past its lease expiry and then act on a belief it is still the leader; only the resource can reject that late write. Raft's term and Postgres's timeline id are the same idea; in the project, the routing epoch checked by every shard's fence row.
</details>

### Q16. Why are application-level dual writes dangerous during resharding, and what do you use instead?
<details><summary>Answer</summary>

Two writes are not atomic: a crash or failure of either leaves silent divergence, and concurrent updates can be applied in different orders on the two sides. Use a snapshot plus an ordered change stream from the source's write-ahead log (logical replication, CDC), which has the source's commit order; keep the source authoritative until verification and cutover; use an epoch-checked cutover and a reverse stream for rollback.
</details>

### Q17. Why is an XOR of per-row hashes not enough to verify a data copy, and what do you add?
<details><summary>Answer</summary>

XOR is order independent, but pairs of identical hashes cancel (two duplicate rows XOR to zero), and a missing row plus a duplicated row can cancel out. Add the row count and a second, differently combined hash (a SUM of another hash slice, or a different hash function), and compare per range or slot so a mismatch is localized.
</details>

### Q18. How does Spanner achieve external consistency, and what does it cost?
<details><summary>Answer</summary>

TrueTime returns a time interval [earliest, latest] with bounded uncertainty (a few ms in the paper). A transaction picks a commit timestamp at least `TT.now().latest` and does commit wait: it does not release its writes until `TT.now().earliest` is greater than that timestamp. Any transaction that starts after it finished then gets a later timestamp, which gives strict serializability. Cost: each read-write transaction waits about the clock uncertainty (up to about 2 x epsilon), plus Paxos round trips and two-phase commit across groups. Without such clocks, CockroachDB uses hybrid logical clocks with a maximum offset and restarts reads in the uncertainty window.
</details>

### Q19. Why is last-write-wins dangerous, and when is it acceptable?
<details><summary>Answer</summary>

It treats the wall clock as truth: with clock skew a causally later write can carry an earlier timestamp and lose; concurrent writes silently disappear. Acceptable for idempotent overwrites of whole values where losing a concurrent update is harmless, or for immutable-once-written data. Otherwise use version vectors with merge, CRDTs, or avoid multi-writer conflicts by routing each item to one writer.
</details>

### Q20. When would you choose Cassandra, DynamoDB or MongoDB over Postgres, and what do you give up?
<details><summary>Answer</summary>

Cassandra (wide-column): very high write rates and multi-datacenter availability with known queries, such as time-ordered events; you give up ad-hoc queries, joins, cheap multi-row transactions and strong consistency by default, and you must model one table per query with bounded partitions. DynamoDB: managed key-value and document access with known access patterns and predictable low latency; you give up flexible queries (design keys and GSIs up front), strong reads on GSIs, and cost predictability under hot partitions. MongoDB: aggregates read and written as a unit with flexible schema; you give up cross-document relationships and (mostly) cross-document transactions. Default to Postgres until a measured requirement (write volume, dataset size, availability across regions, access pattern) cannot be met.
</details>

### Q21. What does Redis `WAIT` guarantee?
<details><summary>Answer</summary>

`WAIT n timeout` blocks the connection until at least n replicas acknowledge the connection's earlier writes or the timeout passes, and returns how many acknowledged. It narrows the window in which a failover loses acknowledged writes, but it is not consensus: acknowledging replicas can fail, and the promoted replica might not be one that acknowledged. Redis Cluster replication remains asynchronous by default.
</details>

### Q22. Compare two-phase commit and sagas, and say when you would use neither.
<details><summary>Answer</summary>

2PC gives atomicity and isolation across participants, but needs durable prepare on each, holds locks across round trips, couples the availability of all participants, and blocks in-doubt participants if the coordinator fails (unless the coordinator is itself replicated by consensus). Sagas give eventual atomicity through local transactions and idempotent compensations; intermediate states are visible and some actions cannot be compensated. Use neither when you can co-locate the data in one shard (best), where a local transaction suffices.
</details>

---

## Part 2: Interview-style prompts (4)

Time box: 35-45 minutes each, whiteboard or paper, speak aloud. A prompt is not an invitation to recite the lesson; ask clarifying questions first.

### Prompt A: "Our Postgres primary is at 85% write CPU and growing 6% per month. Take us to 10x."
Prompt details if asked: orders system, 50M rows today, 70% reads / 30% writes, peak 1,000 requests/s, a team of six engineers, 99.9% availability target, a nightly backup that no longer fits the window.

<details><summary>What a strong answer contains</summary>

* Clarifies workload (read/write mix, hot tables, transaction shapes, p99 targets) and measures before acting: `pg_stat_statements`, lock waits, WAL and fsync, index bloat.
* Exhausts cheap options in order: query and index fixes, batching and group commit, connection pooling, caching, a bigger node (state the ceiling and the cost curve), read replicas for the 70% reads with RYW handling (LSN tokens), partitioning for backup and vacuum, archiving old rows.
* Computes headroom: at 85% today and 6% monthly growth the node saturates in ln(1/0.85) / ln(1.06) = 2.8 months, so there is urgency; absorbing 10x the load at 6% per month is ln(10) / ln(1.06) = 39.5 months (about 3.3 years) of growth, so the design must buy years, not weeks.
* Chooses a sharding plan only when justified: shard key `user_id`, fixed slots (say 4,096), directory, routing with epochs, id scheme, what becomes scatter (order-id lookup, reports) and what becomes a lookup table (email uniqueness).
* Migration plan: snapshot plus change stream, per-slot verification with count and two hashes, freeze windows, epoch fencing, rollback stream, cleanup in small batches.
* Failure analysis: shard outage blast radius (1/N of users), failover with RPO/RTO numbers, hot shard detection (max/mean), what the application loses permanently (cross-shard transactions and joins).
* Names the alternatives (Citus, Vitess-style middleware, a NewSQL system) and why or why not.
</details>

### Prompt B: "Design the data layer of a multi-tenant SaaS across two regions; tenants range from 10 users to 200,000; availability target 99.99%."
Prompt details if asked: US and EU, data residency required for EU tenants, billing must not double charge, admins must see accurate usage within a minute.

<details><summary>What a strong answer contains</summary>

* Decides the unit of placement: tenant (home region), directory-based placement so a whale tenant can be moved or split; EU tenants pinned to EU.
* Avoids multi-leader conflicts by giving each tenant a single home region for writes (not LWW multi-master); cross-region replicas for read locality and disaster recovery, with stated RPO/RTO (async cross-region: seconds of RPO; synchronous cross-region: tens to hundreds of ms per commit).
* Maps operations to guarantees: billing/charge idempotency with an idempotency key and a single authority (linearizable or serializable per tenant), usage counters eventually consistent (CDC to analytics, within a minute), sign-up uniqueness via a global lookup in the home region.
* Failure modes: region loss (promotion with fencing, which tenants lose their unreplicated tail), partition between regions, failover storms, split brain prevention (3 voters across 3 failure domains).
* Capacity estimation with numbers; hot tenant handling; backup and restore tested; observability (per-tenant and per-shard metrics).
* Honest 99.99% arithmetic: about 52.6 minutes per year of allowed downtime; failover RTO of 30-60 s consumes a visible share; design for fewer, shorter failovers.
</details>

### Prompt C: "Walk me through resharding a 10 TB users database from 8 to 12 shards with no downtime."
<details><summary>What a strong answer contains</summary>

* Computes data moved: with fixed slots assigned evenly, going from 8 to 12 shards the four new shards each take 1/12 of the data from the old ones, so 4/12 = 1/3 moves, about 3.33 TB. With `hash mod N` placement a key stays only if `x mod 8 == x mod 12`, which over a period of 24 holds for residues 0-7, so 8/24 stay and 2/3 move, about 6.67 TB: twice the movement.
* Mechanism: consistent snapshot plus ordered change stream (logical decoding or the system's native tool), throttle bulk copy against latency SLOs, size targets for twice the steady event rate, per-slot verification (count and two hashes), batch cutovers with a short write freeze and an epoch bump checked by the shards, reverse replication during a soak, then batched cleanup.
* Time estimate with throughput numbers (for example 3.33 TB at 100 MB/s is 33,300 s, about 9.3 hours of pure copy; at a throttled 40 MB/s about 23 hours) and why you would run it for days.
* Pitfalls named: sequences and id collisions, foreign keys and unique constraints that were global, hot rows at cutover, backfill saturating source I/O, replication slots pinning WAL, stale routers.
* Rollback and abort criteria; runbook; what you monitor (lag, error rate, p99, freeze duration, per-shard max/mean).
</details>

### Prompt D: "After last night's database failover, customers report missing orders and a few double charges. Diagnose and prevent it."
Prompt details if asked: Postgres with one asynchronous replica per shard, a failover manager with a 30 s TTL, orders written then a payment API called in the same request.

<details><summary>What a strong answer contains</summary>

* Hypotheses ranked with evidence to collect: (1) asynchronous replication: acknowledged orders in the lag window were lost on promotion (compare WAL positions at failover, `pg_stat_replication` history, the replica's `pg_last_wal_receive_lsn`, orders acknowledged in logs but absent); (2) split brain or a late-fenced old primary accepting writes (two timelines, application logs naming the old node after promotion time); (3) double charge: client or load balancer retried after a timeout during failover, and the payment call is not idempotent, or the order write was lost and the payment already succeeded (a dual write).
* Reconstruction plan: ledger of acknowledged orders from request logs, compare with surviving rows, find the divergent tail on the old primary (re-clone or rewind) and recover recoverable rows by reapplying them.
* Prevention: synchronous quorum for the order commit (RPO 0) at the stated latency cost, or accept RPO and make the client protocol retry-safe; idempotency keys on order creation and on payment; the outbox for payment requests; fencing (STONITH, lease demotion, epoch checked by the resource); three-voter decision making; promote the replica with the highest LSN; failover drills with a checksum oracle (the module's Lab 4).
* Communicates impact in numbers (rows lost = rate x lag), a timeline, and a blameless postmortem structure.
</details>

---

## Scoring rubric for the interview prompts

Score each criterion from 0 to 4. A criterion at 4 means the answer would persuade a skeptical staff engineer; 2 is acceptable but with gaps;
0 is absent or wrong. Total is out of 28 per prompt.

| Criterion | 0-1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Requirements and clarifying questions | Starts designing immediately | Asks generic questions | Pins read/write mix, scale, availability and consistency needs | Also states non-goals and the invariants that must never break |
| Estimation | None, or a number without units | Order-of-magnitude without derivation | Derives rates, sizes and move volumes with units | Cross-checks two ways, states assumptions, finds the binding constraint |
| Mechanism correctness | Wrong or hand-wavy (for example "quorum gives strong consistency") | Right components, vague on how they interact | Correct mechanisms for replication, placement, move and failover | Also explains why alternatives fail (dual writes, mod placement, lease-only fencing) |
| Consistency reasoning | "Strong" vs "eventual" only | Names models, applies them loosely | Maps each operation to the weakest sufficient guarantee and mechanism | Also identifies where the guarantee holds or breaks during failover and migration |
| Failure analysis | Happy path only | Lists failures without consequences | Walks through detection, impact, recovery with RPO and RTO numbers | Covers partitions, split brain, stale actors, overload from retries, and drills to prove it |
| Trade-offs and alternatives | One design presented as obvious | Mentions alternatives | Compares with a table or criteria, picks and justifies | States what would change the decision (numbers, thresholds) and the cost of reversing it |
| Communication | Disorganized | Understandable but rambling | Structured, diagrams, summarizes | Concise, checks in with the interviewer, adapts when challenged |

Bands: 24-28 strong hire / staff-level; 18-23 hire with coaching; 12-17 borderline, repeat after revisiting the labs; below 12 re-read
the lesson sections named in the answer and repeat. Self-scoring bias is real: have a peer or a recording audit your two weakest criteria.
