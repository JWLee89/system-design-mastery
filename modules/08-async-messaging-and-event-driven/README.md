# Module 08: Asynchronous Processing, Messaging and Event-Driven Design

Estimated effort: 7 days at 1.5-3 hours/day. Prerequisites: module 00 (estimation, Little's law), module 04 (transactions, isolation, WAL), module 01 (timeouts, retries over a network). Companion files: `labs.md`, `project.md`, `drills.md`, `review.md`.

---

## 1. Why this matters

A synchronous request path has one failure policy: if any dependency is slow or down, the user waits or sees an error. Moving work off the request path turns "must succeed now" into "must succeed eventually".

It buys **decoupling** (a new fraud-scoring consumer of `OrderPlaced` needs no change to the order service), **buffering** (a 500 req/s downstream can sit behind a producer that bursts to 5,000 req/s for 20 s if the buffer holds 90,000 messages and the mean rate stays below 500), and **failure isolation** (the email provider is down for 40 minutes, orders still complete, mail drains afterward).

It costs **eventual consistency** (the "order placed" screen and the warehouse disagree for an interval you must design around), **duplicates and reordering** (every durable networked messaging system is at-least-once somewhere, so correctness moves into consumers), **operational surface** (brokers, partitions, groups, offsets, DLQs, schema registries), and **debuggability** (no stack trace across a queue; you need correlation IDs, module 12).

Production incident shapes this module prevents:

* A service writes to its database, then publishes to the broker, and dies between the two: the order exists and nobody else ever hears of it.
* A consumer charges a card, crashes before acknowledging, and the broker redelivers: a double charge.
* One malformed message throws; the consumer restarts, rereads it, throws again. The partition is stuck, lag grows linearly, everything behind it is late.
* A downstream recovers and all clients retry at the same exponentially spaced instants: a retry storm knocks it over again.
* A rebalance storm: processing exceeds `max.poll.interval.ms`, consumers are evicted, rejoin, rebalance, and the group spends its time not consuming.

The goal is to design, size and verify a pipeline whose end state is provably correct under crashes, duplicates, reordering and partial failure, and to say precisely what "exactly-once" does and does not mean.

---

## 2. Mental model

There are two fundamentally different abstractions that both get called "a queue".

**A queue (broker-tracked, per-message state).** Messages are items in a work list. The broker tracks the state of each one: ready, delivered-in-flight (invisible), acknowledged (deleted). Delivering a message to one consumer hides it from others. Ack deletes it. No ack within the timeout makes it ready again. Examples: RabbitMQ classic and quorum queues, Amazon SQS, ActiveMQ. The broker does the bookkeeping; consumers are cheap and interchangeable; ordering is weak or per-group; a message is gone once consumed (no replay).

**A log (consumer-tracked, position-based).** Messages are immutable entries in an append-only sequence, each with a monotonically increasing offset. Reading does not change anything. Each consumer (group) remembers a position (offset). Deleting is by retention policy (time, size, or compaction), never by consumption. Examples: Apache Kafka, Redpanda, Amazon Kinesis, Apache Pulsar (which offers both models). The broker is a dumb, fast, replicated file; consumers carry the state; ordering is total within a partition; you can rewind and replay.

```mermaid
flowchart LR
    subgraph Q["Queue model (SQS / RabbitMQ)"]
      direction LR
      P1[Producer] --> QQ[("ready: m5 m6 m7<br/>in-flight: m3 m4")]
      QQ -->|deliver, hide| C1[Consumer A]
      QQ -->|deliver, hide| C2[Consumer B]
      C1 -->|ack = delete| QQ
    end
    subgraph L["Log model (Kafka / Redpanda)"]
      direction LR
      P2[Producer] --> LL["p0: 0 1 2 3 4 5 6 7 ..."]
      LL -->|"group G reads at offset 5"| C3[Consumer G1]
      LL -->|"group H reads at offset 2"| C4[Consumer H1]
    end
```

The single most useful sentence in this module: **a queue distributes work; a log distributes facts.** If you want "run this job exactly one of N workers", a queue is natural. If you want "N independent systems each see every event, in order, and a new system can be added next year and rebuild its state from day one", a log is natural.

Everything else in this module (partitioning, consumer groups, semantics, idempotency, sagas, outbox) follows from one underlying fact: **a message is an unreliable report that something happened, delivered over a network to a process that can crash at any instruction.** Reliability is something you build at the endpoints (the end-to-end argument, Saltzer, Reed and Clark, 1984), not something you buy from the broker.

---

## 3. Why async, quantitatively

### 3.1 Buffering and the stability condition

Model a consumer pool as a server with service rate mu (messages/s, total across workers) and arrivals at rate lambda. Utilization rho = lambda / mu.

* If rho < 1 on average, queue length is bounded in expectation but still bursty. For M/M/1, mean number in system L = rho / (1 - rho); at rho = 0.5 it is 1, at 0.9 it is 9, at 0.99 it is 99. By Little's law, L = lambda * W, so mean time in system W = 1 / (mu - lambda). The hockey stick is the same as in module 00.
* If rho >= 1 for any sustained period, the queue grows without bound at (lambda - mu) messages/s. A queue does not fix overload; it converts overload into latency, then into memory or disk exhaustion, then into data loss when retention expires.
* **Burst absorption.** With a burst of rate b for duration t on top of steady lambda < mu, the peak backlog is (b - mu) * t. Backlog drains at (mu - lambda), so drain time is t * (b - mu) / (mu - lambda). Example: mu = 1,000/s, lambda = 600/s, burst b = 5,000/s for 30 s. Peak backlog = 4,000 * 30 = 120,000 messages; drain time = 120,000 / 400 = 300 s. The queue turned a 30 s spike into 5 minutes of added latency and zero failures. Check it with `sdm sim queue` and with a lab.
* **Headroom is a design input, not a luxury.** If you run at rho = 0.95, drain after a 5-minute outage of the consumer is outage * lambda / (mu - lambda) = 300 * 0.95 mu / (0.05 mu) = 5,700 s, about 95 minutes. At rho = 0.5 it is 300 s. The catch-up time formula, `catch_up = backlog / (mu - lambda)`, is the reason consumers should be provisioned for 2-3x steady state, not 1.1x.

### 3.2 What async does not fix

It does not add capacity (only more mu does). It does not remove latency requirements: "confirmation email within 5 s at p99" is an SLO on queue wait plus processing, and needs a lag alert (section 10). It makes read-your-writes harder: after `POST /orders` returns 202, `GET /orders/42` may show `PENDING`; return the resource in `PENDING` state written synchronously, a status URL, or a version token the client passes to reads. Stay synchronous when the caller needs the result to continue, when the work is milliseconds against a highly available dependency, or when failure must fail the user action. A common staff-level answer is a hybrid: authorize the card synchronously, fulfill asynchronously.

---

## 4. Queues versus logs: the comparison

| Property | Queue (RabbitMQ, SQS) | Log (Kafka, Redpanda, Kinesis) |
|---|---|---|
| Unit of state | Per message (ready / in-flight / acked) | Per consumer group per partition: one offset |
| Delivery | Broker pushes (RabbitMQ) or consumer pulls (SQS) | Consumer pulls batches |
| Ordering | RabbitMQ: FIFO per queue until redelivery or multiple consumers; SQS Standard: best effort; SQS FIFO: per message group | Total order per partition; none across partitions |
| Parallelism limit | Number of consumers (any number) | Number of partitions per group (consumers beyond P sit idle) |
| Retention | Until acked (SQS standard default 4 days, max 14) | Time/size based, independent of consumption; or compacted |
| Replay | No (once acked, gone) | Yes: reset offset |
| Multiple independent readers | Needs fan-out topology (exchange, SNS) with a copy per reader | Free: each group has its own offset |
| Per-message ops (delay, priority, TTL, selective retry) | Native or cheap | Not native: build with extra topics |
| Throughput order of magnitude | Tens of thousands msg/s per queue; hardware dependent | Hundreds of thousands to millions msg/s per cluster by batching and sequential IO; hardware dependent |
| Failure of one slow message | Others proceed (it just is redelivered later) | Blocks its partition (head-of-line blocking) unless you design around it |
| Choose when | Task distribution, per-job retry/delay/priority, simple ops, variable workers | Event streams, multiple consumers, replay, stream processing, high throughput, audit |
| Avoid when | You need replay, long retention, many independent readers | You need per-message delay/priority, tiny scale where cluster ops dominate |

Throughput figures are order-of-magnitude and depend on message size, replication, fsync policy and hardware; measure them in the labs.

Pulsar and Kinesis blur the lines (Pulsar has shared subscriptions with per-message ack on top of a log; Kinesis is a sharded log with a per-shard throughput cap, 1 MB/s or 1,000 records/s write per shard as documented). Do not memorize product features; classify by state location: who remembers what has been processed, the broker per message, or the consumer per position?

---

## 5. Partitions, keys and ordering

### 5.1 Mechanism

A topic is split into P partitions. Each partition is a replicated append-only log with its own offset sequence starting at 0. A producer chooses the partition: explicit, round-robin/sticky for null keys, or `hash(key) mod P` for keyed messages (Kafka's default partitioner uses murmur2 on the key bytes). Offsets are per partition; `(topic, partition, offset)` identifies a record uniquely. There is **no global order** across partitions. The only order guarantee is: records produced to the same partition by the same producer are appended in send order (with the idempotent producer, even across retries up to the in-flight limit; section 8), and consumers read a partition in offset order.

So "ordering" in practice means "ordering per key", achieved by sending all events of one entity (order 42) to one partition. Cross-entity ordering is almost never needed and is expensive.

### 5.2 The cost of ordering

Order is not free; it caps parallelism and creates hot spots.

* **Parallelism ceiling.** Within a consumer group, one partition is read by at most one consumer. Maximum useful consumers = P. A key's events are processed serially, so throughput per key is at most the single-message processing rate, 1 / service_time. If handling an `OrderUpdated` takes 20 ms, one order can absorb at most 50 updates/s.
* **Hot keys.** Under Zipf-skewed keys (use `sdm gen events` with skewed users) one partition receives a disproportionate share. If one key holds 20% of traffic and P = 12, that partition carries 20% + 80%/12 = 26.7% instead of 8.3%: 3.2x the mean load. Fixes: salt the key where order per sub-key is enough (`key = user_id + ":" + (hash(event_id) mod 8)`), split the hot key's processing into a worker pool downstream and accept weaker ordering, or relax the requirement.
* **Head-of-line blocking.** One slow or failing record blocks every record behind it in the partition. Section 9 covers handling.
* **Retries break order.** If message m1 fails and is retried later via a retry topic while m2 for the same key proceeds, m2 is processed before m1. You must either block the key (stop processing the partition), accept reordering and make handlers order-insensitive (version numbers, "last write wins by sequence"), or both.
* **Changing P re-maps keys.** `hash(key) mod P` changes when P changes, so a key's new events land on a different partition than its older ones: ordering across the boundary is lost and stateful consumers (aggregations keyed by partition) break. Kafka allows only increasing P. Plan P up front for the 2-3 year horizon, or migrate with a new topic and dual-write/replay.

### 5.3 Choosing the partition count

Let T be target topic throughput (MB/s or msg/s), Tp the measured max per-partition producer throughput, Tc the measured max per-partition consumer throughput. Then:

```
P >= max(T / Tp, T / Tc)
```

then round up for headroom (2x) and for the consumer count you want to scale to. Example: T = 50,000 msg/s, one consumer handles 2,500 msg/s of your real business logic (DB write included), so Tc = 2,500 gives P >= 20; with 2x headroom choose 40. Upper pressures: each partition costs file handles, memory for indexes and replication fetchers, and increases leader election/recovery time and end-to-end latency a bit. Do not pick 1,000 partitions "just in case" on a small cluster. Typical production topics: 6 to 100 partitions.

### 5.4 Consumer-side ordering pitfalls

* **Parallelism inside a consumer breaks order.** If a consumer hands records to a thread pool, completions are out of order. Preserve per-key order by sharding to worker queues by `hash(key) mod W`.
* **Commit only contiguous completion.** With out-of-order completion, you may commit offset N only if every offset below N is done; otherwise a crash skips unfinished work. Track a per-partition low-watermark of completed offsets.
* **Multiple producers to one key.** Order between two producers is whatever order the broker receives; there is no happens-before. If the order must reflect a business sequence (version 7 before version 8), put the version in the message and let the consumer reject stale versions.

---

## 6. Consumer groups, offsets, rebalances, retention, compaction

### 6.1 Groups and assignment

A consumer group is a set of consumers sharing a group ID that jointly consume a topic. The coordinator (a broker) assigns each partition to exactly one member. Two groups are fully independent. Offsets are stored by the group as committed positions (in Kafka, the internal `__consumer_offsets` topic; a commit is itself a record, compacted by key `(group, topic, partition)`).

* **Committed offset = the next offset to read** (last processed + 1) by Kafka convention. Off-by-one here is a classic duplicate/loss bug.
* **Commit timing defines delivery semantics.** Commit before processing: crash after commit and before processing loses the message (at-most-once). Commit after processing: crash between processing and commit redelivers (at-least-once). Section 7.
* **Auto-commit** (`enable.auto.commit=true`, default interval 5 s in the Java client) commits the positions returned by the last poll on a timer: the records you haven't finished may be marked committed. Disable it for anything that matters and commit after the effect.

### 6.2 Rebalances

A rebalance reassigns partitions when membership changes: a consumer joins, leaves, is declared dead (no heartbeat within `session.timeout.ms`, 45 s default in recent Java clients; heartbeats every `heartbeat.interval.ms`, 3 s default), or fails to call `poll()` within `max.poll.interval.ms` (5 min default). Eager rebalancing stops all consumers in the group, revokes everything, then reassigns ("stop the world"). The cooperative sticky protocol (KIP-429) revokes only the partitions that move. Static membership (`group.instance.id`) lets a restarting consumer rejoin without triggering a rebalance if it returns within the session timeout.

Costs and failure behavior:

* During an eager rebalance the group consumes nothing: pause = detection time + join/sync time, typically seconds, tens of seconds with large groups and big state.
* Duplicates around rebalances: records processed but not yet committed at revocation are redelivered to the new owner. Commit in the revoke callback.
* **Zombie consumers**: a consumer that was evicted but is still running (long GC, partition) continues processing and writing side effects while the new owner does the same. Fencing is required for correctness: a generation/epoch number carried to the sink, or a transactional producer epoch, or a DB-side check `WHERE owner_epoch <= $mine`.
* **Rebalance storm** (a feedback loop): processing slows (a slow downstream) -> poll interval exceeded -> eviction -> rebalance -> redelivery of uncommitted work -> more load -> slower. Mitigations: smaller `max.poll.records`, raise `max.poll.interval.ms` to a bound you can justify, do slow work on a separate thread while continuing to poll (with `pause()`), static membership, cooperative protocol, and bounded per-message timeouts.

### 6.3 Retention and compaction

Retention is independent of consumption.

* **Time/size retention**: `retention.ms` (Kafka default 7 days), `retention.bytes`. Segment files are deleted whole when the newest record in a segment is older than the limit, so the effective retention is slightly longer than configured. **If a consumer's committed offset points below the earliest retained offset, it gets an out-of-range error and must apply `auto.offset.reset` (earliest or latest), which means silent loss or silent reprocessing.** A consumer that is down longer than retention loses data. The first lag alert must therefore be on time-to-expiry, not only on size.
* **Log compaction** (`cleanup.policy=compact`): the log retains at least the most recent value for each key; older records for the same key are removed by a background cleaner. A record with a null value is a **tombstone**, retained for `delete.retention.ms` (default 24 h) so slow consumers see the delete, then removed. Compaction makes a topic a changelog of a table: replay it from offset 0 and you rebuild current state, with size proportional to distinct keys rather than history. Properties: the head (active segment) is never compacted, so consumers may still see multiple versions of a key; offsets are preserved (gaps appear); ordering of survivors is preserved. Compaction is not a database: you cannot read by key without consuming.
* Choose delete-retention for events (facts that expire) and compaction for state (latest value wins), or both (`compact,delete`).

Choose delete-retention for facts that expire and compaction for state. Unbounded retention (tiered storage) gives unlimited replay at storage cost and a growing schema-evolution burden.

Sizing: 5,000 msg/s * 1 KB * 7 days = 5 MB/s * 604,800 s = about 3.0 TB before replication; replication factor 3 makes about 9 TB. Always compute this before choosing retention.

---

## 7. Delivery semantics, and what exactly-once really means

### 7.1 The three semantics

Consider a producer P, a broker B and a consumer C. The network can drop, delay and duplicate messages; processes can crash between any two instructions.

* **At-most-once**: send and do not retry; commit before processing. A failure loses the message. Never duplicates. Use for lossy telemetry where a gap is cheaper than a duplicate.
* **At-least-once**: retry until acknowledged; commit after processing. A failure after the effect but before the ack duplicates. Nothing is lost (given durability). This is the default and the correct baseline for anything important.
* **Exactly-once delivery** in the sense of "the message crosses the network exactly one time and the receiver processes it one time" is impossible in the general case: it is the Two Generals problem. If the ack is lost, the sender cannot distinguish "message lost" from "message arrived, ack lost". Any protocol must choose between possibly losing and possibly duplicating.

What is achievable is **exactly-once effect** (also: effectively-once): the observable state of the system is as if each message were processed once, built from at-least-once delivery plus idempotent or atomic processing. Three real mechanisms:

1. **Idempotent producer** (broker-side dedup). With `enable.idempotence=true` (default since Kafka 3.0), the broker assigns the producer a Producer ID (PID); the producer numbers each record batch per partition with a sequence number; the leader rejects a batch whose sequence is not the next expected one, treating a repeat of an already-appended batch as a duplicate (acked, not appended). This removes duplicates caused by **producer retries within one producer session** for one partition, and preserves order across retries up to 5 in-flight requests. It does not dedupe if the producer process restarts (new PID) and re-sends from application state, nor across partitions, nor application-level duplicates (the same business event produced twice by buggy code).
2. **Transactions** (Kafka KIP-98; supported by Redpanda): with a stable `transactional.id`, a producer can atomically write to multiple partitions **and** commit consumer offsets (`sendOffsetsToTransaction`) in one transaction. Consumers with `isolation.level=read_committed` see only committed records (they read up to the last stable offset, LSO, and skip aborted records). A new producer with the same `transactional.id` bumps an epoch and fences the old one (zombie fencing). This yields exactly-once **for read-process-write cycles whose input and output are both Kafka topics** (Kafka Streams' `exactly_once` processing guarantee is built on this).
3. **Idempotent consumer** (effect-side dedup): record a unique message ID (or `(partition, offset)`) atomically with the side effect in the same transactional store. A redelivery finds the ID and skips. This is the only mechanism that extends to non-Kafka sinks (a SQL database, an HTTP API with idempotency keys).

**Why Kafka-style exactly-once stops at the Kafka boundary.** A transaction atomically commits Kafka writes and offsets. It cannot atomically commit an email, a Stripe call, or a Postgres row, because those are outside the transaction coordinator. Writing to Postgres and then committing a Kafka offset is a dual write with a crash window between the two. The effect-side dedup (3) closes that window by making the redelivery harmless. Engineers say "we have exactly-once" when they mean one of these specific things; make them say which.

### 7.2 Exactly-once pitfalls (checklist)

* Producer restarts after a crash and re-sends from its own state with a new PID: broker dedup does not apply. Fix: stable business IDs and consumer-side dedup, or an outbox with stable row IDs.
* Dedup by `(partition, offset)` breaks if the topic is re-created, replayed into another topic, or the data is reprocessed by a replay tool; dedup by a business-level message ID survives these.
* Dedup state in a different store from the effect: crash between "recorded ID" and "applied effect" loses the effect; the reverse duplicates it. The two writes must be one transaction (or the dedup record must be derived from the effect, e.g., a unique constraint on `(order_id, payment_attempt)`).
* Non-idempotent external side effects (SMTP, webhooks, SMS): you cannot make these exactly-once without the provider's idempotency key. Pattern: persist "intent to send, id=X", send with X, record the result; accept that a crash can duplicate, and minimize the window.
* `read_committed` consumers lag behind the LSO: one long-running or hung transaction stalls visibility of everything after it in that partition. Set `transaction.timeout.ms` deliberately.
* Exactly-once across clusters or to a database requires idempotent writes; MirrorMaker-style replication is at-least-once.
* Dedup windows are finite (section 8.2); a duplicate that arrives after the window is a new message.

---

## 8. Idempotency: keys, scope and windows

An operation is idempotent if applying it twice has the same effect as applying it once. `SET balance = 100` is idempotent; `balance += 10` is not; `INSERT` with a unique key plus `ON CONFLICT DO NOTHING` is.

### 8.1 Design

* **Natural idempotency** where possible: upserts, `SET` semantics, "mark order 42 shipped" (state transition with a guard `WHERE status = 'PAID'`), conditional writes with versions (`UPDATE ... WHERE version = $expected`).
* **Idempotency keys** where not: a unique ID generated by the **originator** and stable across retries. For HTTP APIs, the client sends `Idempotency-Key: <uuid>` and the server stores `(key, request_hash, response)`; a repeat returns the stored response; a repeat with a different request hash is an error (422/409). Generated at the point where the intent first exists, not at retry time. A UUID generated inside the retry loop defeats the purpose.
* **Message IDs**: assign at the producer (UUIDv7 or a deterministic hash of business identity like `order_id + ':' + event_type + ':' + version`). Deterministic IDs make independent re-derivation (replay, outbox re-publish) produce the same ID.

### 8.2 The dedup table and its window

The classic implementation: a table `processed_messages(consumer, message_id PRIMARY KEY, processed_at)` in the same database as the effect, written in the same transaction:

```sql
BEGIN;
INSERT INTO processed_messages(consumer, message_id) VALUES ('payments', $1)
  ON CONFLICT DO NOTHING;
-- if rows_affected = 0: duplicate; COMMIT (nothing else) and ack the broker
-- else: apply the effect, then COMMIT
COMMIT;  -- then ack/commit offset; crash here => redelivery => skipped
```

Window sizing. A dedup record must outlive the **maximum possible redelivery delay**: broker retention for replays, plus producer retry horizon, plus consumer outage time you tolerate. If it is shorter, a late duplicate is applied twice. Storage = rate * window * (row bytes + index overhead). Example: 1,000 msg/s * 24 h = 86.4 million rows; at about 60 bytes per row plus a similar amount of index overhead, roughly 10 GB (approximate; measure with `pg_total_relation_size`). At 7 days it is about 70 GB, and you need a partition-by-day scheme to drop old data cheaply (`DROP PARTITION`, not `DELETE`, which creates dead tuples and vacuum load). SQS FIFO deduplicates by `MessageDeduplicationId` for a fixed 5-minute interval: a duplicate outside it is accepted as new; this is a window, not a guarantee.

**Alternative that needs O(partitions) state**: for single-partition, in-order consumption into a transactional sink, store `(topic, partition, last_applied_offset)` in the sink in the same transaction as the effect, and skip any record with `offset <= last_applied_offset`. This makes the sink the source of truth for the consumer position (it also removes the need for broker offset commits) and needs no window. It fails if the same message can reappear at a different offset (producer duplicates) or if processing is parallel within a partition.

**Dedup is not enough when order matters.** A stale message arriving after a newer one is not a duplicate. Use versions: `UPDATE ... SET ..., version = $v WHERE id = $id AND version < $v`.

### 8.3 Idempotency key failure modes

* **Key generated per attempt** (inside the retry loop): double charges despite "idempotency". Generate at intent creation and persist before sending.
* **Key recorded after the effect, in another store**: rare duplicate after a crash. Use one transaction, or derive the key from the effect with a unique constraint.
* **In-flight duplicate**: both attempts run concurrently because the key is inserted only on completion. Insert it as `IN_PROGRESS` first; the second attempt gets 409 or waits.
* **Window shorter than the replay horizon**: duplicates days later after a replay. Window >= retention + replay horizon, or add version checks.
* **Same key, different payload**: wrong response replayed. Store and compare a payload hash.
* **Unbounded table**: slow inserts and bloat. Partition by day and drop old partitions.

---

## 9. Retries, backoff, jitter, poison messages and DLQs

### 9.1 Retries done correctly

Retry only **transient** failures (timeouts, 503, connection reset, deadlock, serialization failure). Do not retry **permanent** ones (400, validation error, deserialization failure, business-rule rejection): they will fail identically forever.

**Exponential backoff** spaces attempts: `delay_n = min(cap, base * 2^n)`. Without **jitter**, all clients that failed together retry together; with 10,000 clients failing at t=0 and base = 100 ms, every retry wave is a 10,000-request spike at 100 ms, 300 ms, 700 ms... Randomization spreads them. The AWS Architecture Blog post "Exponential Backoff and Jitter" (Marc Brooker, 2015) compares variants:

* **Full jitter**: `sleep = U(0, min(cap, base * 2^n))`. Best or near-best on total work and completion time in that article's simulations; a sound default.
* **Equal jitter**: `sleep = d/2 + U(0, d/2)`. Keeps a minimum delay but retains some clustering.
* **Decorrelated jitter**: `sleep = min(cap, U(base, prev * 3))`. Each delay depends on the previous one; similar to full jitter in performance.

**Retry amplification.** If a call chain has depth D and each layer makes up to r attempts, the bottom layer sees up to r^D requests per user request. Depth 3 with 3 attempts each is 27x load on an already struggling dependency. Rules: retry at one layer only (usually the outermost that has an idempotency key); use a **retry budget** (retries <= 10% of first attempts, per client, the style of budget described in the Google SRE book); honor `Retry-After`; add a circuit breaker (module 07). Bound total time with a deadline, not only an attempt count.

**Retries are only safe with idempotency.** The decision tree is: is the operation idempotent? If not, can you make it so (key)? If not, do not auto-retry; escalate.

### 9.2 Poison messages and head-of-line blocking

A **poison message** deterministically fails processing: malformed payload, schema mismatch, a business invariant violated, a bug triggered by one input. In a log, an unbounded in-place retry blocks the partition: lag grows linearly at lambda messages/s, a pure symptom of "consumer is alive, offset is not moving".

Patterns, from simplest:

1. **Bounded in-place retry then skip to DLQ.** Retry N times with backoff in the consumer; if still failing, publish the record plus failure metadata (original topic/partition/offset, exception class, attempt count, timestamp, consumer version) to a **dead-letter queue/topic**, then commit past it. The partition continues. This sacrifices per-key order for the failed message; if order matters for that key you must also park subsequent messages of the same key (or halt).
2. **Retry topics with delay tiers** (non-blocking retries). On a transient failure, publish to `orders.retry.1m` (delay 1 min), then `orders.retry.10m`, then `orders.dlq`. A tier consumer waits until `record.timestamp + delay` (pausing the partition rather than sleeping past `max.poll.interval.ms`) before processing, then re-publishes to the main topic or processes directly. The main partition never blocks, at the cost of reordering. The delay tiers imitate backoff; add jitter by choosing among tiers or adding a random per-message delay.
3. **Queue systems** do this natively: SQS visibility timeout plus `maxReceiveCount` in a redrive policy that moves to a DLQ; RabbitMQ dead-letter exchanges on reject/expiry/overflow, with `x-death` headers counting.

**A DLQ is a work queue for humans, not a trash can.** Requirements: an alert when depth > 0 (or a rate), tooling to inspect, fix and **redrive** (replay to the original topic, idempotently), retention longer than your on-call response time, and an owner. A DLQ without alerting is silent data loss with extra steps. Distinguish: *poison* (code or data bug, needs a fix then redrive), *transient exhausted* (dependency was down >N retries; redrive after recovery), and *business reject* (not a DLQ case; model as a normal domain event).

Dangers: a DLQ overflow during a downstream outage (everything is "poison" for an hour) can move millions of valid messages; use a circuit breaker so that a systemic failure pauses consumption (and lets lag grow) instead of dead-lettering. Rule of thumb: **if more than a small fraction (say 1-5%) of recent messages fail, stop consuming; a high failure rate means the system is broken, not the messages.**

---

## 10. Backpressure and lag

**Backpressure** is any mechanism by which a slow consumer slows the producer, or by which a bounded buffer says "no". Without it, the queue absorbs everything until memory/disk/retention is exhausted. Mechanisms: bounded in-memory channels (blocking send), bounded broker queues with reject/overflow policy (RabbitMQ `x-max-length` with `overflow=reject-publish`, SQS in-flight limits), consumer prefetch limits (RabbitMQ `basic.qos`), `pause()`/`resume()` on Kafka partitions, producer `max.block.ms` and `buffer.memory`, HTTP 429/503 with `Retry-After` at the ingress, admission control (module 07).

Choose where the pressure lands: **shed load early and explicitly** (reject new work at the edge with 429) rather than late and implicitly (messages expire at the back of a 6-hour queue and the user has long left). A queue's maximum acceptable wait is a product decision: if work older than 60 s is worthless (a live price tick), use a short TTL and drop stale messages; if never worthless (payments), bound the queue by capacity and push back.

### 10.1 Lag is the key metric

**Consumer lag** for a partition = `log_end_offset - committed_offset`. Total lag = sum over partitions. Three views, each necessary:

| Metric | Formula | Answers |
|---|---|---|
| Offset lag | `LEO - committed` | How much backlog (messages) |
| Time lag (age of oldest unprocessed) | `now - timestamp(record at committed offset)` | Is the SLO being met? (this is what users feel) |
| Lag trend | `d(lag)/dt` | Is the consumer keeping up (<=0) or falling behind (>0) |

Interpretation: lag = 0 constant is healthy; lag growing linearly means mu < lambda (add consumers or shed); lag sawtooth tied to batch jobs is fine; lag stuck at a constant non-zero with a flat committed offset on one partition is a poison message or a stuck consumer; lag on all partitions rising after a deploy is a regression in per-message time; lag rising on one partition is a hot key or a skewed assignment. Time-to-clear = `lag / (mu - lambda)`; if mu <= lambda it is infinite and the alert should say so. Alert on **time lag** against the SLO plus **trend**, and on **time-until-retention-expiry** for the oldest unprocessed record. Report committed-offset movement (a stalled offset with a live consumer) separately: lag can look stable while nothing is progressing if the producer is also idle.

Kafka-compatible tooling exposes this (`rpk group describe <group>` in Redpanda prints per-partition current offset, log end offset and lag); in Prometheus it usually comes from an exporter or the broker's metrics endpoint.

---

## 11. Task queues, delayed jobs, priorities, fan-out and fan-in

### 11.1 Task queue design (visibility timeout and heartbeats)

A work queue with at-least-once semantics works by **leases**. The consumer receives a message and gets an exclusive lease for `visibility_timeout`. If it does not ack within the lease, the message becomes visible and another worker takes it. The lease length must be tuned:

* Too short: slow-but-healthy jobs get duplicated (two workers run the same job). If P99 job time is 40 s and the timeout is 30 s, about 1% of jobs run twice at minimum.
* Too long: after a worker crashes, the job sits invisible for the whole timeout; recovery latency = timeout.
* Standard answer: lease = k * P99 job time with a **heartbeat** that extends it (`ChangeMessageVisibility` in SQS; periodic lease renewal in a DB queue) while the worker is demonstrably alive, plus a hard maximum. A heartbeat from a worker that is alive but wedged lies; bound total runtime.
* Always assume duplicates; every job is idempotent. SQS Standard is at-least-once with best-effort ordering by documentation; SQS FIFO adds ordering per `MessageGroupId` and 5-minute dedup.

A minimal **Postgres-backed job queue** (fine to roughly several thousand jobs/s; beyond that, use a broker) demonstrates the lease mechanism:

```sql
-- claim a batch
UPDATE jobs SET state = 'running', locked_until = now() + interval '30 seconds',
                attempts = attempts + 1
WHERE id IN (
  SELECT id FROM jobs
  WHERE state IN ('ready','running') AND run_at <= now()
        AND (state = 'ready' OR locked_until < now())
  ORDER BY priority DESC, run_at
  FOR UPDATE SKIP LOCKED
  LIMIT 10)
RETURNING id, payload;
-- heartbeat: UPDATE jobs SET locked_until = now() + interval '30 seconds' WHERE id = $1 AND state = 'running';
-- finish:    UPDATE jobs SET state = 'done' WHERE id = $1;
-- poison:    WHERE attempts >= 5 => state = 'dead'
```

`FOR UPDATE SKIP LOCKED` lets concurrent workers claim disjoint rows without blocking on each other. Add an index on `(priority DESC, run_at) WHERE state <> 'done'`. This one table also provides delayed jobs (`run_at`) and priorities.

### 11.2 Delayed, scheduled and priority jobs

* **DB table with `run_at`**: poll `run_at <= now()`; poll interval adds latency; fine to thousands/s.
* **SQS**: `DelaySeconds` up to 15 minutes; longer needs another tool.
* **RabbitMQ TTL + dead-letter exchange**: classic queues expire messages only at the head, so a long-TTL message blocks shorter ones behind it; use one queue per delay tier.
* **Kafka**: no native delay; use fixed delay tier topics with the consumer pausing until due.
* **Redis sorted set by due time**: `ZRANGEBYSCORE` for due items; durability and single-claimer semantics (the `ZREM` return value, or a Lua script) are on you.
* **Cron-like jobs** fire twice when two scheduler instances run: use leader election or a claim row `(job, scheduled_time) PRIMARY KEY`.

True priority queues are rare and costly. Prefer **separate queues per class** with weighted polling (say 8:3:1, all weights non-zero to prevent starvation) or **dedicated consumer pools** for the high class: isolation beats priority because a low-priority flood cannot consume high-priority workers. RabbitMQ has `x-max-priority` (keep levels few); Kafka has none, so use separate topics. Strict priority starves low classes under sustained high load: define aging or a minimum share.

### 11.3 Patterns

* **Work queue (competing consumers)**: one queue, N workers, each job to one worker. Scale by adding workers.
* **Pub/sub (fan-out)**: every subscriber gets every message. In a log, each subscriber is a group. In a queue system, each subscriber has its own queue bound to a topic/exchange (SNS->SQS, RabbitMQ fanout exchange).
* **Fan-out / fan-in (scatter-gather)**: split a job into N subtasks (fan-out), aggregate results (fan-in). The hard part is the join: you need a correlation ID, a counter or a set of completed subtask IDs stored durably, a **timeout** for missing replies (partial results policy), and idempotent counting (a duplicate completion must not be counted twice: store the set of subtask IDs, not an integer, or use `INSERT ... ON CONFLICT` and `count(*)`).
* **Request-reply over messaging**: correlation ID and reply topic/queue; timeouts are mandatory; beware of using it to reinvent synchronous RPC with worse latency.
* **Competing consumers with order**: partition by key, section 5.

---

## 12. The dual-write problem, the outbox, CDC and the inbox

### 12.1 The problem

A service must change its database and publish an event. These are two systems with no shared transaction.

```mermaid
sequenceDiagram
    participant S as Service
    participant D as Database
    participant B as Broker
    S->>D: BEGIN; INSERT order; COMMIT
    D-->>S: ok
    Note over S: crash here
    S--xB: publish OrderPlaced (never sent)
```

* Order A (DB then publish): crash between them leaves the order committed with no event. Downstream never learns. This is **lost event**.
* Order B (publish then DB): the DB commit fails or the process crashes after publishing. Downstream acts on an order that does not exist. This is a **phantom event**.
* Publish inside the DB transaction (publish before commit): a commit failure leaves a phantom; a publish failure rolls back needlessly; holding a transaction open across a network call extends lock hold time.
* Retrying does not help: the failure is a crash, not an error you can catch.

### 12.2 Transactional outbox

Write the event as a row in an `outbox` table **in the same local transaction** as the state change. A separate relay publishes outbox rows to the broker and marks them published. Atomicity is supplied by the database; delivery to the broker is at-least-once (a crash between publish and mark re-publishes).

```mermaid
flowchart LR
    A[Service] -->|"one transaction"| DB[("orders + outbox")]
    DB -->|poll or WAL tail| R[Relay]
    R -->|"publish (at-least-once)"| K[("Broker topic")]
    K --> C[Consumers: inbox dedup]
```

Schema essentials: `outbox(id bigserial or uuid, aggregate_type, aggregate_id, event_type, payload jsonb, created_at, published_at null)`. The `id` doubles as the message ID for downstream dedup. Per-aggregate ordering: the relay must publish rows for one aggregate in commit order and use `aggregate_id` as the partition key.

Relay variants:

| Variant | Mechanism | Latency | Ordering pitfalls | Cost |
|---|---|---|---|---|
| Polling publisher | `SELECT ... WHERE published_at IS NULL ORDER BY id LIMIT n`, publish, `UPDATE` | poll interval (50 ms-1 s) plus publish | **Sequence gaps**: a `bigserial` id is assigned at insert, not commit. Transaction 1 gets id 10 and is slow; transaction 2 gets id 11 and commits; the poller sees 11 and marks "last seen = 11", then 10 commits and is skipped forever. Fix: poll by `published_at IS NULL` (not by high-water id), or by a commit-ordered source | Query load; polling index must be partial (`WHERE published_at IS NULL`); table growth needs cleanup |
| Multiple pollers | `FOR UPDATE SKIP LOCKED` | same | Two pollers can publish rows of one aggregate out of order; shard pollers by `hash(aggregate_id)` | Complexity |
| CDC (log-based) | Read the DB's WAL (Postgres logical decoding via a replication slot, MySQL binlog), e.g., Debezium | Tens of ms | Order = commit order from the WAL, so no gap problem | An extra system; **an inactive replication slot makes Postgres retain WAL indefinitely and can fill the disk**: monitor `pg_replication_slots` and set `max_slot_wal_keep_size` |

With CDC you can also skip the polling relay by writing outbox rows only (insert-only; the connector reads inserts), then delete old rows in batches. Debezium ships an outbox event router transformation for this. CDC without an outbox table (streaming table changes directly) leaks your internal schema as a public contract; prefer the outbox so the event is a deliberate, versioned message.

The outbox converts the dual-write failure from "silently wrong" into "possibly duplicated", which idempotent consumers handle.

### 12.3 The inbox pattern

The mirror image on the consumer: an `inbox(message_id PRIMARY KEY, ...)` row inserted in the **same transaction** as the consumer's state change (the dedup transaction of section 8.2). The consumer acks the broker after commit. Together outbox + inbox deliver an end-to-end **exactly-once effect** across services built on at-least-once transport. If the consumer's effect must itself emit an event (payment captured -> `PaymentCaptured`), the same transaction writes state change, inbox row and outbox row: the consumer is simultaneously an inbox and outbox participant.

---

## 13. Distributed transactions: 2PC, sagas, and why not

### 13.1 Two-phase commit and why services avoid it

2PC: a coordinator asks all participants to **prepare** (durably promise to commit, holding locks); on unanimous yes it tells them to **commit**, otherwise to abort. Problems:

* **Blocking.** If the coordinator crashes after participants prepared and before it decided, they hold locks and wait; they cannot unilaterally commit or abort. Transaction availability is the product of all participants' and the coordinator's availability (5 participants and a coordinator at 99.9% each is about 99.4%).
* **Latency**: at least two round trips and forced fsyncs on the critical path, with locks held throughout.
* **Coupling**: participants must speak the same protocol (XA); brokers, SaaS APIs and most NoSQL stores do not.
* **Debris**: in Postgres, `PREPARE TRANSACTION` leaves transactions that survive restarts, hold locks and block vacuum until resolved (`max_prepared_transactions` defaults to 0).

2PC remains correct and used inside one database system (Spanner runs 2PC across Paxos groups, where each participant is itself replicated). The advice is "not across independently deployed services and third parties", the view of Helland's "Life beyond Distributed Transactions" (2007): transactions scoped to one entity, messages between entities.

### 13.2 Sagas

A **saga** (Garcia-Molina and Salem, "Sagas", SIGMOD 1987) breaks a long-lived transaction into a sequence of local transactions T1..Tn, each with a **compensating** transaction C1..Cn-1 that semantically undoes it. If Tk fails, run C(k-1)..C1. A saga provides atomicity-ish (all or compensated) and consistency, **but not isolation**: intermediate states are visible to others.

```mermaid
stateDiagram-v2
    [*] --> OrderPending
    OrderPending --> PaymentCaptured: payment ok
    OrderPending --> Cancelled: payment declined
    PaymentCaptured --> InventoryReserved: stock ok
    PaymentCaptured --> Refunding: out of stock
    Refunding --> Cancelled: refund done
    InventoryReserved --> Shipped: label created
    InventoryReserved --> Releasing: shipping failed
    Releasing --> Refunding: stock released
    Shipped --> [*]
    Cancelled --> [*]
```

**Orchestration vs choreography**

| | Orchestration (a coordinator drives) | Choreography (services react to events) |
|---|---|---|
| Control flow | Explicit in one place (state machine/workflow) | Implicit, distributed across handlers |
| Coupling | Orchestrator knows all participants | Participants know event types, not each other |
| Visibility | Easy to see saga state; one place for timeouts | Hard: reconstruct from event traces |
| Failure handling | Central retry/timeout/compensation policy | Each service handles its own, cyclic dependencies appear |
| Risks | Orchestrator becomes a god service; its state must be durable | "Distributed spaghetti", hidden cycles, hard to add a step |
| Choose when | More than ~3 steps, compensation logic, timeouts, business visibility | 2-3 steps, independent reactions, teams own their pieces |

**Design rules for compensations**

1. Each step and each compensation must be **idempotent** and **retryable until success** (a compensation that can fail permanently needs a manual-intervention path).
2. Compensation is **semantic**, not a rollback: you cannot un-send an email; you send a correction. A refund is a new transaction, with fees possibly not returned.
3. Order steps so the **hard-to-compensate or irreversible step is last** (the **pivot**): reserve stock, then authorize payment, then capture, then ship. Steps before the pivot are compensable; steps after it must be retryable until they succeed.
4. Persist saga state **before** sending the command; combine with the outbox so "state transition + next command" is atomic.
5. Every step has a **timeout** and a defined outcome (compensate, escalate).
6. **Lack of isolation** creates anomalies (lost updates, dirty reads of a PENDING order). Countermeasures: a *semantic lock* (the order is in `PENDING`; other operations on it are rejected or queued), commutative updates, versioned reads (reject if the version changed), and re-reading before acting.

A saga outcome must be **eventually one of two terminal states**, and the end-state auditor in the project checks exactly that: no order stuck in an intermediate state beyond a timeout.

---

## 14. Event sourcing and CQRS: when and when not

**Event sourcing**: the source of truth is the ordered sequence of domain events per aggregate; current state is a fold over events. Writes append `(aggregate_id, seq, type, data)` under `UNIQUE(aggregate_id, seq)` for optimistic concurrency; reads rebuild state, accelerated by snapshots (say every 100 events). **CQRS** separates the write model (commands, invariants) from denormalized read models (projections), often fed by the event stream, but it is independent of event sourcing.

Use when audit and history are real requirements (ledgers, "what did we know on 3 March"), when replaying into new read models is valuable, when read and write shapes differ greatly, or when business events are the natural domain language. Do not use for CRUD domains with little behavior, when strong write-to-read consistency is needed everywhere, when the team is new to it and the deadline is near, or when data must be erasable and you have no plan for it.

Costs, plainly:

* **Read-your-writes**: projections lag. Return the new state from the command handler, or pass a version token and wait for the projection to reach it.
* **Event schema is forever**: old events cannot be edited; you need upcasters or versioned handlers indefinitely.
* **Rebuild time**: 2 billion events at 20,000 events/s is 100,000 s, over 27 hours. Plan snapshots, parallel rebuilds and blue/green projections.
* **Erasure**: GDPR deletion from an immutable log needs per-subject encryption keys and crypto-shredding.

The pragmatic position: use an **event log as integration** (outbox-published events) broadly; adopt **full event sourcing** only in bounded contexts that benefit (payments ledger, inventory movements, audit).

---

## 15. Schema evolution and compatibility

Messages outlive code: a consumer deployed today may read a message written two years ago, and tomorrow's producer writes messages that yesterday's consumers read. State compatibility in the direction of the deployment order you actually use.

* **BACKWARD**: the new schema can read data written with the old one. Upgrade consumers first, then producers (the Confluent Schema Registry default).
* **FORWARD**: the old schema can read data written with the new one. Upgrade producers first.
* **FULL**: both. **\*_TRANSITIVE** variants check against all previous versions, needed when old data lives forever (compacted topics, event sourcing).

**Avro.** Binary data carries no field tags; the reader needs the writer's schema and resolves against its own. Adding a field **with a default** is fully compatible; adding one without a default breaks BACKWARD (the new reader has nothing for old data). Removing a field is FORWARD-safe only if it had a default. Renames need aliases. Type changes are allowed only along promotions (int to long, float, double; string and bytes). Adding an enum symbol breaks old readers unless the enum has a default.

**Protobuf.** The wire format is keyed by field number. Never reuse or renumber a field; when removing one, mark number and name `reserved`. Adding fields is compatible both ways (unknown fields are skipped, absent ones take defaults). Treat type changes as breaking except within wire-compatible families (int32, uint32, int64, uint64, bool share varint encoding but differ in range and sign handling). proto2 `required` made any removal breaking, which is why proto3 dropped it.

**JSON** has no schema by default: use a registry or JSON Schema, apply the **tolerant reader** rule (ignore unknown fields, tolerate absent optional ones), and never change the meaning of an existing field.

Rules: add optional fields only, with defaults. A breaking change is a **new event type or version** (`OrderPlaced.v2`) dual-published until all consumers migrate, or a new topic. Enforce compatibility in CI, not review. Wrap payloads in an **envelope** (event ID, type, time, correlation ID, schema version). Keep internal DB fields out of events. Consumers tolerate unknown enum values and route undecodable records to the DLQ with the raw bytes, so a schema mismatch is recoverable.

---

## 16. Batch versus stream, and designing for replay

**Batch** processes a bounded dataset (minutes to hours of latency, simple completeness, recovery by rerunning with overwrite output); **stream** processes unbounded input (milliseconds to seconds, always-on, recovery by checkpoint/offset). Streams add **time**: *event time* (when it happened) versus *processing time* (when you saw it). Windows (tumbling, sliding, session) are defined on event time; a **watermark** is the engine's estimate that no event with timestamp below W will still arrive; records behind it are *late* and get dropped, side-output, or trigger an update to an emitted result. See Akidau et al., "The Dataflow Model" (VLDB 2015) and *Streaming Systems*. Lambda architecture (batch plus stream computing the same result) duplicates logic; Kappa (one stream; reprocess by replaying the log with new code) works when the log retains enough history. Use the simplest thing that meets the latency SLO.

Replay is the log's superpower, and only works if designed for:

* **Deterministic, idempotent handlers**: no `now()` or randomness in decisions; take time from the event.
* **Separate state building from side effects**: replaying a projection must not re-send emails. Guard side-effect handlers with "already sent" records keyed by event ID.
* **Replay into a new group or target**, never over the live one; verify (`sdm util checksum` on exported rows), then switch.
* **Version handlers**: today's code over two-year-old events needs upcasting. Retention must cover the replay horizon, or use snapshots plus a compacted topic.
* **Throttle replays** so they do not starve live traffic. Order is preserved per key within a topic, not across topics.
* **Test it**: a game day that resets an offset and checks the end state is unchanged is the acceptance test for idempotent consumers.

---

## 17. Failure modes: symptoms and causes

| Symptom | Likely cause | Mitigation |
|---|---|---|
| Effect count > message count | At-least-once + non-idempotent handler | Idempotency key/inbox; unique constraints |
| DB rows without matching events | Dual write; auto-commit before processing; retention expiry | Outbox; commit after processing; retention alerts |
| One partition's lag rises, offset flat | Poison message, hot key, stuck consumer | Bounded retries + DLQ; key salting |
| Lag rising on all partitions, many rebalances | Rebalance storm, slow downstream | Cooperative protocol, smaller batches, bounded timeouts |
| Dependency load spikes in waves after recovery | No jitter, retries at several layers | Full jitter, retry budget, breaker |
| Lag and broker disk grow without bound | rho >= 1, no backpressure | Scale, shed at the edge, bound queues |
| Silent loss after an outage | Down longer than retention; `auto.offset.reset=latest` | Alert on time-to-expiry; choose reset deliberately |
| Older value overwrites newer | Side-topic retries, multiple producers, parallel handlers | Versioned writes; per-key serialization |
| Orders stuck in an intermediate state | Lost command/reply; failing compensation | Timeouts, auditor, retried compensation, manual queue |
| Postgres disk fills with WAL | Inactive CDC replication slot | Monitor slots; `max_slot_wal_keep_size` |
| Two consumers act on one partition | Evicted consumer still running | Fencing epochs checked at the sink |

---

## 18. Rust examples

All snippets are std-only, edition 2024, and were compiled with `rustc --edition 2024`. They are mechanisms, not production code.

### 18.1 A partitioned append-only log with offsets, retention and out-of-range reads

Shows: key-hash partitioning, per-partition offsets, `base_offset` advancing under retention, and the out-of-range condition that forces `auto.offset.reset` decisions. Note that `DefaultHasher` is not stable across Rust releases or processes; a real system fixes the hash (Kafka uses murmur2) so that key-to-partition mapping is stable forever.

```rust
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone)]
struct Record {
    offset: u64,
    key: String,
    value: Vec<u8>,
}

#[derive(Default)]
struct Partition {
    records: Vec<Record>,
    /// Offset of records[0]; advances when retention deletes the head.
    base_offset: u64,
}

impl Partition {
    fn append(&mut self, key: &str, value: &[u8]) -> u64 {
        let offset = self.base_offset + self.records.len() as u64;
        self.records.push(Record { offset, key: key.to_string(), value: value.to_vec() });
        offset
    }
    /// Read up to `max` records starting at `offset`. Err carries the earliest valid offset.
    fn read(&self, offset: u64, max: usize) -> Result<&[Record], u64> {
        if offset < self.base_offset {
            return Err(self.base_offset);
        }
        let start = (offset - self.base_offset) as usize;
        let start = start.min(self.records.len());
        let end = (start + max).min(self.records.len());
        Ok(&self.records[start..end])
    }
    fn truncate_head(&mut self, n: usize) {
        let n = n.min(self.records.len());
        self.records.drain(..n);
        self.base_offset += n as u64;
    }
}

struct Topic {
    partitions: Vec<Partition>,
}

impl Topic {
    fn new(n: usize) -> Self {
        Topic { partitions: (0..n).map(|_| Partition::default()).collect() }
    }
    fn partition_for(&self, key: &str) -> usize {
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        (h.finish() % self.partitions.len() as u64) as usize
    }
    fn produce(&mut self, key: &str, value: &[u8]) -> (usize, u64) {
        let p = self.partition_for(key);
        (p, self.partitions[p].append(key, value))
    }
}

fn main() {
    let mut t = Topic::new(3);
    for i in 0..6 {
        let (p, o) = t.produce("order-42", format!("evt{i}").as_bytes());
        println!("order-42 -> partition {p} offset {o}");
    }
    let p = t.partition_for("order-42");
    let part = &mut t.partitions[p];
    part.truncate_head(2);
    match part.read(0, 10) {
        Err(earliest) => println!("offset 0 out of range; earliest = {earliest}"),
        Ok(r) => println!("{} records", r.len()),
    }
    let recs = part.read(part.base_offset, 10).unwrap();
    println!("{} records from base, first offset {} key {} ({} bytes)", recs.len(), recs[0].offset, recs[0].key, recs[0].value.len());
}
```

Expected output: all six `order-42` events land in one partition with offsets 0..5 (the partition number varies with the hasher); after `truncate_head(2)`, reading offset 0 returns `Err(2)`: the consumer is told the earliest valid offset, exactly the "offset out of range" case.

### 18.2 An idempotent consumer with a dedup table

The essential property is that "claim the message ID" and "apply the effect" are one atomic step. Here a single `&mut self` stands in for a database transaction; in SQL it is the `INSERT ... ON CONFLICT DO NOTHING` from section 8.2.

```rust
use std::collections::{HashMap, HashSet};

/// Stand-in for a database: balances plus a dedup table. In a real system both
/// live in the SAME database so one transaction covers them.
#[derive(Default)]
struct Db {
    balances: HashMap<String, i64>,
    processed: HashSet<String>, // PRIMARY KEY (message_id)
}

struct Msg {
    id: String,
    account: String,
    delta: i64,
}

impl Db {
    /// Equivalent to: BEGIN; INSERT INTO processed(id) ... ON CONFLICT DO NOTHING;
    /// if rows_affected = 1 { apply effect }; COMMIT;
    fn handle(&mut self, m: &Msg) -> bool {
        if !self.processed.insert(m.id.clone()) {
            return false; // duplicate: skip effect, still ack the broker
        }
        *self.balances.entry(m.account.clone()).or_insert(0) += m.delta;
        true
    }
}

fn main() {
    let mut db = Db::default();
    let batch = [
        Msg { id: "m1".into(), account: "a".into(), delta: 10 },
        Msg { id: "m2".into(), account: "a".into(), delta: 5 },
        Msg { id: "m1".into(), account: "a".into(), delta: 10 }, // redelivery
    ];
    let applied = batch.iter().filter(|m| db.handle(m)).count();
    println!("applied {applied}, balance a = {}", db.balances["a"]);
    assert_eq!(db.balances["a"], 15);
}
```

### 18.3 Exponential backoff with full and decorrelated jitter

A tiny xorshift PRNG avoids a crate dependency (illustrative; use a proper RNG library in production, and seed per process so that clients do not share a sequence).

```rust
use std::time::Duration;

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    /// Uniform in [0, bound)
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound.max(1)
    }
}

/// "Full jitter": sleep = U(0, min(cap, base * 2^attempt)).
fn full_jitter(rng: &mut XorShift, base: Duration, cap: Duration, attempt: u32) -> Duration {
    let exp = base.as_millis().saturating_mul(1u128 << attempt.min(30));
    let ceiling = exp.min(cap.as_millis()) as u64;
    Duration::from_millis(rng.below(ceiling + 1))
}

/// "Decorrelated jitter": sleep = min(cap, U(base, prev * 3)).
fn decorrelated(rng: &mut XorShift, base: Duration, cap: Duration, prev: Duration) -> Duration {
    let lo = base.as_millis() as u64;
    let hi = (prev.as_millis() as u64 * 3).max(lo + 1);
    let v = lo + rng.below(hi - lo);
    Duration::from_millis(v.min(cap.as_millis() as u64))
}

fn main() {
    let mut rng = XorShift(0x9E3779B97F4A7C15);
    let (base, cap) = (Duration::from_millis(100), Duration::from_secs(30));
    for attempt in 0..8 {
        println!("attempt {attempt}: {:?}", full_jitter(&mut rng, base, cap, attempt));
    }
    let mut prev = base;
    for _ in 0..4 {
        prev = decorrelated(&mut rng, base, cap, prev);
        println!("decorrelated: {prev:?}");
    }
}
```

Exercise: compute the mean and the maximum of 10,000 simulated clients' first-retry times with and without jitter and plot the histogram of retry arrival times in 50 ms buckets; the jitterless version is a single spike.

### 18.4 An outbox poller sketch

A lost ack makes the broker see the message while the relay still believes it failed: the next cycle republishes. The output shows broker messages exceeding orders, which is the at-least-once cost the inbox absorbs. The relay stops at the first failure to preserve order.

```rust
use std::collections::VecDeque;

#[derive(Debug, Clone)]
struct OutboxRow {
    id: u64,
    topic: String,
    key: String,
    payload: String,
    published: bool,
}

/// What a business transaction does: change state AND insert an outbox row,
/// atomically (here: a single &mut borrow stands in for BEGIN..COMMIT).
struct Database {
    orders: Vec<(u64, String)>,
    outbox: Vec<OutboxRow>,
    next_id: u64,
}

impl Database {
    fn place_order(&mut self, order_id: u64) {
        self.orders.push((order_id, "PLACED".into()));
        self.next_id += 1;
        self.outbox.push(OutboxRow {
            id: self.next_id,
            topic: "orders".into(),
            key: order_id.to_string(),
            payload: format!("{{\"type\":\"OrderPlaced\",\"order_id\":{order_id}}}"),
            published: false,
        });
    }
}

trait Broker {
    /// Returns Err if the publish was not acknowledged (it may still have landed).
    fn send(&mut self, topic: &str, key: &str, payload: &str) -> Result<(), String>;
}

struct FlakyBroker {
    log: Vec<String>,
    fail_ack_every: u32,
    calls: u32,
}

impl Broker for FlakyBroker {
    fn send(&mut self, _t: &str, key: &str, payload: &str) -> Result<(), String> {
        self.calls += 1;
        self.log.push(format!("{key}:{payload}")); // message lands...
        if self.calls % self.fail_ack_every == 0 {
            return Err("ack lost".into()); // ...but the ack does not
        }
        Ok(())
    }
}

/// One poll cycle: SELECT ... WHERE NOT published ORDER BY id LIMIT n
/// (FOR UPDATE SKIP LOCKED if several pollers run), publish, then mark.
/// A crash between send and mark => duplicate on next cycle: at-least-once.
fn poll_once(db: &mut Database, broker: &mut impl Broker, limit: usize) -> usize {
    let mut pending: VecDeque<usize> = db
        .outbox
        .iter()
        .enumerate()
        .filter(|(_, r)| !r.published)
        .map(|(i, _)| i)
        .take(limit)
        .collect();
    let mut sent = 0;
    while let Some(i) = pending.pop_front() {
        let r = db.outbox[i].clone();
        match broker.send(&r.topic, &r.key, &r.payload) {
            Ok(()) => {
                db.outbox[i].published = true;
                sent += 1;
            }
            Err(_) => break, // stop at first failure to preserve per-key order
        }
    }
    sent
}

fn main() {
    let mut db = Database { orders: vec![], outbox: vec![], next_id: 0 };
    for o in 1..=5 {
        db.place_order(o);
    }
    let mut b = FlakyBroker { log: vec![], fail_ack_every: 3, calls: 0 };
    let mut cycles = 0;
    while db.outbox.iter().any(|r| !r.published) {
        cycles += 1;
        poll_once(&mut db, &mut b, 10);
    }
    println!("cycles={cycles} broker_messages={} (orders=5)", b.log.len());
}
```

Run it: with `fail_ack_every = 3`, five orders take 3 cycles and produce 7 broker messages (2 duplicates). Consumers must dedup on the outbox row `id`.

---

## 19. Day-by-day plan (7 days, 1.5-3 h each)

Before day 1: build tools (`cargo build --release` in `tools/`), start `infra/compose/kafka.yml` (Redpanda, port 9092, console 8082) and `postgres.yml` (5432); keep `observability.yml` available for lag graphs.

| Day | Theory (read) | Hands-on | Output |
|---|---|---|---|
| 1 | Sections 1-4: async math, queues vs logs | `labs.md`: produce a million events with `sdm gen events` into Redpanda; measure throughput vs batch size and `acks`; `sdm sim queue` drain-time prediction vs measurement | Throughput table; predicted vs measured drain time |
| 2 | Sections 5-6: partitions, groups, offsets, retention | `labs.md`: consumer groups and rebalances; partition-key ordering experiment (hot key skew) | Partition load histogram; rebalance pause measurements |
| 3 | Section 10 and 11: lag, backpressure, task queues | `labs.md`: lag under a slow consumer, find mu and the catch-up time; visibility-timeout lab on the Postgres job queue | Lag graph; formula check `backlog/(mu-lambda)` |
| 4 | Section 7-8: semantics, idempotency | `labs.md`: kill consumers and the broker mid-stream, count loss and duplicates; implement the idempotent consumer; verify with `sdm util checksum` | Loss/dup counts before/after dedup |
| 5 | Section 9, 12: retries, DLQs, outbox | `labs.md`: dual-write failure demonstration on Postgres first, then the outbox; DLQ and retry-topic design with a poison message | Dual-write failure evidence; DLQ runbook |
| 6 | Sections 13-15: 2PC, sagas, ES/CQRS, schemas | `labs.md`: saga with injected failures through `sdm proxy`; schema evolution compatibility exercise | State diagram; compensation table |
| 7 | Sections 16-17, `drills.md`, `review.md` | Start `project.md`: order pipeline skeleton, outbox, auditor design; write the design doc sections Requirements, Estimation, Failure analysis | Design doc draft |

The project (`project.md`) extends beyond day 7: expect 2-3 further sessions to build the full pipeline, run 1M generated orders with random failures injected via `sdm proxy`, and pass the end-state auditor. Do `drills.md` for estimation practice (retention sizing, partition count, catch-up time, dedup table size) and finish with `review.md`.

---

## 20. Anti-patterns and interview traps

Anti-patterns:

1. "Kafka gives us exactly-once, so no dedup": only inside Kafka; the DB write is outside.
2. Dual write without an outbox ("publish after commit usually works").
3. Auto-commit offsets on a consumer with side effects.
4. Infinite in-place retry of a poison message, or the opposite: dead-lettering everything during an outage.
5. Retries without jitter, or at every layer (r^D amplification).
6. A queue used to hide overload instead of shedding; unbounded queues.
7. A DB table as an event log without regard for sequence gaps (section 12.2).
8. Messages as hidden RPC: chains of services waiting on replies.
9. CDC straight off tables so the event contract equals the schema.
10. Partition count by guess; key by convenience (country code is Zipf-skewed).
11. Event sourcing everywhere; a DLQ nobody reads; an arbitrary dedup TTL; tests that never kill a consumer between effect and commit.

Interview traps:

* "Design an order pipeline / notification system": state delivery semantics and where idempotency lives in the first minutes: "at-least-once with idempotent consumers keyed by X; the effect and the key in one transaction".
* "How do you guarantee ordering?" Per key via partitioning; state the throughput cost, what retries do to it, and that you do not promise global order.
* "The consumer is slower than the producer": quantify rho, backlog growth, retention horizon, the partition scaling limit, shedding policy and where backpressure lands.
* "Why not 2PC?" Blocking coordinator, availability product, heterogeneous participants; then the saga with compensations and the pivot step.
* "Can you do exactly-once?" Split delivery from effect, name the three mechanisms and their boundaries; mention Two Generals.
* "Lag is rising; debug": all partitions or one? Committed offset moving? Rebalances? Per-message latency regression? Slow downstream? Poison message? Producer rate increase? Walk the tree.

---

## 21. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapter 11 (stream processing), chapter 12 (end-to-end argument), chapter 9 (consensus, atomic commit).
* Gregor Hohpe and Bobby Woolf, *Enterprise Integration Patterns* (Addison-Wesley, 2003): dead letter channel, competing consumers, idempotent receiver.
* Chris Richardson, *Microservices Patterns* (Manning, 2018): sagas, transactional outbox, CQRS.
* Gwen Shapira, Todd Palino, Rajini Sivaram, Krit Petty, *Kafka: The Definitive Guide*, 2nd ed. (O'Reilly, 2021).
* Tyler Akidau, Slava Chernyak, Reuven Lax, *Streaming Systems* (O'Reilly, 2018); and "The Dataflow Model" (VLDB 2015).
* Betsy Beyer et al., *Site Reliability Engineering* (O'Reilly, 2016): overload and cascading failures.
* Hector Garcia-Molina and Kenneth Salem, "Sagas", ACM SIGMOD 1987.
* Pat Helland, "Life beyond Distributed Transactions: an Apostate's Opinion", CIDR 2007; "Data on the Outside versus Data on the Inside", CIDR 2005.
* J. H. Saltzer, D. P. Reed, D. D. Clark, "End-to-End Arguments in System Design", ACM TOCS 1984.
* Jay Kreps, "The Log: What every software engineer should know about real-time data's unifying abstraction" (LinkedIn Engineering blog, 2013); Kreps, Narkhede, Rao, "Kafka: a Distributed Messaging System for Log Processing", NetDB 2011.
* Marc Brooker, "Exponential Backoff and Jitter", AWS Architecture Blog, 2015.
* Apache Kafka documentation (design, log compaction, transactions), KIP-98, KIP-429; Redpanda documentation (`rpk`); PostgreSQL documentation (`FOR UPDATE SKIP LOCKED`, logical decoding).
* Alex Petrov, *Database Internals* (O'Reilly, 2019): commit protocols and replication.
