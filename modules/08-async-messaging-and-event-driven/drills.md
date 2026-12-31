# Module 08 drills: estimation, reasoning, diagrams and failure walkthroughs

Eighteen drills. Do each on paper first, with a timer (5-10 minutes for estimation, 10-15 for diagrams and walkthroughs), then open the answer. Conventions: 1 KB = 1,000 bytes, 1 MB = 10^6 bytes, 1 TB = 10^12 bytes unless stated. A day is 86,400 s. Round only at the end.

| # | Type | Topic |
|---|---|---|
| 1 | Estimation | Burst backlog and drain time |
| 2 | Estimation | Catch-up after a consumer outage, and what headroom buys |
| 3 | Estimation | Retention sizing with replication |
| 4 | Estimation | Partition count from throughput and utilization |
| 5 | Estimation | Hot key skew and salting |
| 6 | Estimation | Dedup (inbox) table size and window |
| 7 | Estimation | Availability of a two-phase commit |
| 8 | Estimation | Retry amplification and budgets |
| 9 | Estimation | Visibility timeout versus job-time distribution |
| 10 | Estimation | Outbox table growth and poll cost |
| 11 | Diagram | Outbox plus inbox, end to end |
| 12 | Diagram | Order saga with the pivot |
| 13 | Failure walkthrough | Crash between effect and offset commit |
| 14 | Failure walkthrough | Broker outage with an outbox |
| 15 | Failure walkthrough | Rebalance storm |
| 16 | Reasoning | Reading lag graphs |
| 17 | Failure walkthrough | Sequence gaps in a polling relay |
| 18 | Reasoning | Dead-lettering during a systemic failure |

---

## Drill 1: Burst backlog and drain time

A consumer pool processes mu = 2,000 messages/s in total. Steady arrivals are lambda = 1,200/s. A flash sale sends b = 9,000 messages/s (total arrival rate during the burst) for 20 s. (a) Peak backlog? (b) Time to drain after the burst ends? (c) How long does the last message of the burst wait? (d) How much broker storage does the peak backlog need at 1 KB per message?

<details><summary>Answer</summary>

(a) During the burst the backlog grows at b - mu = 9,000 - 2,000 = 7,000/s for 20 s: 140,000 messages.

(b) After the burst arrivals fall back to 1,200/s, the backlog shrinks at mu - lambda = 800/s: 140,000 / 800 = 175 s.

(c) The last burst message sits behind the whole backlog, which is served at mu = 2,000/s: 140,000 / 2,000 = 70 s of queueing delay (plus its own service time). The first post-burst arrival waits about the same (a FIFO queue), then waits fall as the backlog drains.

(d) 140,000 x 1 KB = 140 MB. Trivial for a log; the constraint is the 70 s latency, not storage. Whether 70 s is acceptable is a product decision; if work older than 30 s is worthless, shed at the edge or give the burst its own lane.

Check with the lab 5 method: the same arithmetic with mu = 200, lambda = 120 and a 1,000/s burst gives 16,000 and 200 s.
</details>

---

## Drill 2: Catch-up after an outage, and what headroom buys

The consumers have mu = 3,000/s and steady lambda = 2,400/s. All consumers are down for 10 minutes. (a) Backlog at restart? (b) Time to catch up? (c) Repeat with the fleet scaled so mu = 4,800/s. (d) The SLO is "99% of messages within 5 minutes". For which mu does the system meet it after this outage?

<details><summary>Answer</summary>

(a) 2,400/s x 600 s = 1,440,000 messages.

(b) Drain rate mu - lambda = 600/s: 1,440,000 / 600 = 2,400 s = 40 minutes. Utilization 0.8 looks comfortable and still needs 40 minutes to recover from a 10-minute outage (4x the outage).

(c) mu - lambda = 2,400/s: 1,440,000 / 2,400 = 600 s = 10 minutes (same as the outage length, since mu = 2 lambda).

(d) The oldest message is 600 s old at restart (10 minutes), already above the 5-minute SLO regardless of mu: the SLO is violated for any mu during and just after the outage. What mu controls is how long it stays violated: the time until the waiting time falls below 300 s. A message arriving t seconds after restart waits (backlog(t) / mu), with backlog(t) = 1,440,000 - (mu - lambda) t. Require backlog / mu <= 300: backlog <= 300 mu. For mu = 3,000: backlog <= 900,000, reached when 540,000 messages have been drained = 900 s. For mu = 4,800: backlog <= 1,440,000, true immediately at restart: wait is 1,440,000 / 4,800 = 300 s, exactly at the limit and improving. The lesson: the "catch-up" requirement (not only steady state) sets the consumer sizing, and an outage longer than the SLO breaks it unavoidably, which is what multi-AZ consumers are for.
</details>

---

## Drill 3: Retention sizing with replication

A topic receives 8,000 messages/s of 700 bytes on average. Retention is 3 days, replication factor 3, and you want 30% free-space headroom. How much raw disk across the cluster?

<details><summary>Answer</summary>

Ingest rate: 8,000 x 700 B = 5.6 MB/s. Three days = 259,200 s. Logical size = 5.6 x 10^6 x 259,200 = 1.45152 x 10^12 B = 1.45 TB. Replication factor 3: 4.355 TB. Headroom 30% (provision so that data fills 1/1.3 of the disk): 4.355 x 1.3 = 5.66 TB raw.

Per-message overhead (batch headers, index files) adds a few percent; compression (if the payload is JSON, often 3-5x) could cut this by a large factor, so measure it with your real payload. The point of the drill: compute before choosing retention. At 30 days the same topic needs 56.6 TB.
</details>

---

## Drill 4: Partition count

Target: 60,000 msg/s into a topic. One partition accepts at most Tp = 25,000 msg/s from producers. Your consumer does a database write per message and one consumer instance handles Tc = 1,500 msg/s. You want consumers at no more than 70% utilization at peak, and growth of 2x in the next two years. How many partitions?

<details><summary>Answer</summary>

Producer side: 60,000 / 25,000 = 2.4, so at least 3.

Consumer side at full utilization: 60,000 / 1,500 = 40. At 70% target utilization each consumer is planned for 1,050 msg/s: 60,000 / 1,050 = 57.1, so at least 58 consumers, therefore at least 58 partitions (one partition cannot be shared inside a group).

Growth of 2x: 116 partitions. Round up to a number with many divisors so consumer counts divide evenly: 120. P = max(...) = 120, versus a naive "P = 3 because the broker is fast". The consumer bottleneck dictates it. Costs of 120 partitions are small (file handles, replication fetchers) at this size.

Alternative to reduce P: batch the database writes (e.g., 100 messages per transaction) to raise Tc from 1,500 to perhaps 10,000+ and re-do the calculation; fewer partitions would then suffice. Always ask "what limits Tc?".
</details>

---

## Drill 5: Hot key and salting

A topic has 12 partitions and 24,000 msg/s. One key (a very large merchant) produces 20% of all messages, and the rest are spread uniformly. One consumer per partition handles 3,000 msg/s. (a) Load on the hot partition and the imbalance ratio? (b) Does the hot partition keep up, and how fast does lag grow? (c) Salting the hot key into 8 sub-keys: new worst-case load, assuming each sub-key lands on a different partition?

<details><summary>Answer</summary>

(a) The hot key puts 0.2 x 24,000 = 4,800/s on its partition. The other 80% (19,200/s) is spread over 12 partitions: 1,600/s each. Hot partition: 4,800 + 1,600 = 6,400/s, equal to 26.67% of traffic against a mean of 8.33%, ratio 3.2x.

(b) Capacity is 3,000/s. Lag grows at 6,400 - 3,000 = 3,400/s on that partition, while the other 11 partitions run at 1,600/3,000 = 53% utilization. Adding consumers does not help (one partition, one consumer).

(c) Each sub-key carries 4,800 / 8 = 600/s. A partition receiving a sub-key carries 1,600 + 600 = 2,200/s, 73% of capacity: keeps up. Cost: events for the merchant are no longer totally ordered; only per-sub-key order holds, so this is valid only if per-merchant ordering is not an invariant (or if you can order by a version number at the sink). If some partitions receive two sub-keys by hash collision, 1,600 + 1,200 = 2,800/s (93%): marginal; choose the salt count with the collision risk in mind.
</details>

---

## Drill 6: Dedup table size and window

A consumer processes 2,500 messages/s and records every message id in `processed_messages`. Each row costs about 70 bytes in the heap and 60 bytes in the primary key index. (a) Rows and size for a 48-hour window? (b) For 7 days? (c) Why partition by day, and what is the minimum safe window?

<details><summary>Answer</summary>

(a) 2,500 x 48 x 3,600 = 432,000,000 rows. At 130 B per row: 5.616 x 10^10 B = 56 GB (52 GiB).

(b) 2,500 x 7 x 86,400 = 1,512,000,000 rows x 130 B = 196.6 GB.

(c) Deleting expired rows with `DELETE` writes dead tuples and vacuum load comparable to the insert load (about 2,500 deletes/s forever). With daily partitions, expiry is `DROP TABLE` of the oldest partition: instant, no bloat. Minimum safe window = the longest possible redelivery gap: broker retention (if a consumer can replay from an old offset), plus the producer retry horizon, plus the longest consumer outage you tolerate. If the topic retains 7 days and operators may reset offsets, the window must cover 7 days (or you add version checks or switch to the per-partition `last_applied_offset` approach, which needs O(partitions) space but fails if producers can duplicate).
</details>

---

## Drill 7: Availability of a two-phase commit

A distributed transaction needs a coordinator and 5 participants, each with 99.9% availability, and it commits only if all are up. (a) Availability? (b) Downtime per year? (c) Compared with a single 99.9% service? (d) How does a saga change the dependency?

<details><summary>Answer</summary>

(a) 0.999^6 = 0.99401, i.e., 99.40%.

(b) Unavailability = 1 - 0.99401 = 0.5985%. Per year (525,960 min): 3,148 min = 52.5 hours.

(c) A single 99.9% service is down 0.1% x 525,960 = 526 min = 8.8 hours per year. The 2PC transaction is about 6x worse.

(d) With a saga each step is a local transaction with retries and a queue between steps. A temporarily down participant delays the saga (the order stays in an intermediate state) rather than failing the user's request; the intake path needs only the order service plus the broker/outbox. Availability of accepting an order is then about that of the order service; completion latency depends on the others. The price is eventual consistency and compensations. (2PC also holds locks while waiting, which this calculation does not capture.)
</details>

---

## Drill 8: Retry amplification and budgets

A user request goes gateway -> service A -> service B -> database. Each layer retries a failed call up to 3 times (3 attempts in total). The database is failing every request. (a) How many database requests does one user request cause in the worst case? (b) At 2,000 user requests/s, what does the database see? (c) If only the gateway retries? (d) With a per-client retry budget of 10% (retries at most 10% of first attempts) at each layer?

<details><summary>Answer</summary>

(a) Layers that retry: gateway calling A, A calling B, B calling the database. Total attempts multiply: 3 x 3 x 3 = 27 database requests per user request.

(b) 2,000 x 27 = 54,000/s against a database that was probably already struggling at 2,000/s.

(c) Retry only at the outermost layer (the one holding the idempotency key): 3 per user request, 6,000/s.

(d) With a 10% budget at each layer the amplification is bounded by 1.1^3 = 1.33 in the worst case, so at most about 2,660 requests/s. Budgets turn an outage into a mild load increase instead of a 27x multiplier. Add jitter so the retries are not synchronized, and a circuit breaker to stop sending when most calls fail.
</details>

---

## Drill 9: Visibility timeout and the job-time distribution

Job durations are lognormal with median 20 s and p99 90 s. Workers claim jobs with a lease (visibility timeout). (a) Fraction of jobs that exceed a 30 s lease? A 60 s lease? A 120 s lease? A 180 s lease? (b) What does a crash cost in recovery latency for each lease? (c) Design the lease.

<details><summary>Answer</summary>

(a) For a lognormal, ln T is normal with mean ln 20 and standard deviation sigma. p99: ln 90 = ln 20 + 2.326 sigma, so sigma = ln(4.5) / 2.326 = 1.504 / 2.326 = 0.647. The fraction above a lease L is Q(ln(L/20) / 0.647), where Q is the standard normal upper tail.

* 30 s: z = ln 1.5 / 0.647 = 0.627, Q = 26.5%.
* 60 s: z = ln 3 / 0.647 = 1.70, Q = 4.5%.
* 120 s: z = ln 6 / 0.647 = 2.77, Q = 0.28%.
* 180 s: z = ln 9 / 0.647 = 3.40, Q = 0.034%.

Each of those jobs is started a second time while the first is still running (and the second may itself exceed the lease). So the handler must be idempotent regardless; the lease only controls how often duplicates happen.

(b) After a worker crash the job is invisible until the lease expires: recovery latency = lease (30 / 60 / 120 / 180 s), plus polling time.

(c) Short lease plus heartbeat: lease = 30 s, extended every 10 s while the worker is alive, with a hard maximum (say 10 minutes) so a wedged worker cannot hold it forever. Crash recovery is 30 s, the duplicate rate falls to roughly the rate of missed heartbeats (near 0), and slow jobs are fine. Without heartbeat support, a lease of about 3x p99 would be needed (about 270 s), making crash recovery slow.
</details>

---

## Drill 10: Outbox growth and poll cost

An order service commits 1,500 orders/s, each with one 300-byte outbox row. (a) Rows and size per day if you never delete. (b) Steady-state size if the relay marks rows published and a cleaner deletes rows older than 1 hour. (c) The relay polls every 100 ms. Added latency (mean and worst case), and idle query rate? (d) 4 relay instances each polling every 100 ms: idle query rate, and what must you do to keep per-order ordering?

<details><summary>Answer</summary>

(a) 1,500 x 86,400 = 129.6 million rows/day x 300 B = 38.9 GB/day of heap before indexes. Unbounded growth makes the polling index and vacuum slower; the partial index `WHERE published_at IS NULL` keeps the poll cheap but the table still grows.

(b) 1,500 x 3,600 = 5.4 million rows x 300 B = 1.62 GB steady, plus bloat from deletes (use daily or hourly partitions and drop them, or batch-delete).

(c) The event becomes visible to the poller at a uniformly random time within a poll cycle: mean added latency 50 ms, worst case about 100 ms, plus the publish time and the time to process the batch. Idle poll rate: 10 queries/s, cheap with the partial index.

(d) 4 x 10 = 40 idle queries/s. Multiple pollers can publish rows of one order out of order (two pollers take consecutive rows for the same order). Shard pollers by `hash(order_id) mod 4` (each poller handles a disjoint set of aggregates), or use `FOR UPDATE SKIP LOCKED` only for aggregates where order does not matter, or run a single poller with a standby. Also publish with `order_id` as the partition key so the broker keeps per-order order.
</details>

---

## Drill 11: Draw the outbox plus inbox flow from memory

Draw a sequence diagram of an order service and a payment service connected by a broker, showing exactly where atomicity comes from, where duplicates can appear, and how they are neutralized. Mark each crash point and its outcome.

<details><summary>Answer</summary>

```mermaid
sequenceDiagram
    participant C as Client
    participant O as Order service
    participant ODB as Order DB (orders + outbox)
    participant R as Relay
    participant B as Broker
    participant P as Payment consumer
    participant PDB as Payment DB (payments + inbox + outbox)
    C->>O: POST /orders (Idempotency-Key)
    O->>ODB: BEGIN; INSERT order; INSERT outbox(OrderPlaced, event_id); COMMIT
    O-->>C: 202
    Note over O,ODB: crash before COMMIT: nothing exists, client retries with same key
    R->>ODB: SELECT unpublished ORDER BY id
    R->>B: publish(key=order_id, event_id)
    Note over R,B: crash or lost ack here: event published but row unmarked, so it is republished: DUPLICATE
    R->>ODB: UPDATE outbox SET published_at = now()
    B->>P: deliver OrderPlaced
    P->>PDB: BEGIN; INSERT inbox(event_id) ON CONFLICT DO NOTHING
    alt inserted 1 row
        P->>PDB: INSERT charge; INSERT outbox(PaymentCaptured); COMMIT
    else duplicate
        P->>PDB: COMMIT (no effect)
    end
    P->>B: commit offset
    Note over P,B: crash after COMMIT, before offset commit: redelivery, inbox neutralizes the duplicate
```

Key statements: atomicity is local (state + outbox in one transaction, effect + inbox + next outbox row in one transaction). Delivery is at-least-once at two points (relay republish, consumer redelivery). The `event_id` is created inside the originating transaction, so every duplicate carries the same id. The end-to-end effect is exactly-once.
</details>

---

## Drill 12: Draw the order saga with the pivot from memory

Draw the state machine for an order saga with steps: reserve inventory, charge payment, create shipment, send notification. Mark the pivot, the compensations, and the retry policy of each phase. Where would a timeout fire?

<details><summary>Answer</summary>

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Reserved: reserve ok
    Pending --> Cancelled: out of stock
    Reserved --> Paid: charge ok (PIVOT)
    Reserved --> Releasing: charge declined or retries exhausted
    Releasing --> Cancelled: stock released (retried until success)
    Paid --> Shipped: shipment created (retried until success)
    Shipped --> Completed: confirmation sent (retried until success)
    Completed --> [*]
    Cancelled --> [*]
```

* The pivot is the charge: before it, every completed step has a compensation (release stock); after it the saga only moves forward, so shipping and notification are retried until they succeed (with backoff and jitter), and a failure there goes to a human queue instead of undoing payment.
* A variant puts payment first (reserve after charge): then the out-of-stock path needs a refund, which costs fees and customer-visible bank entries. The rule "irreversible step last" argues for reserving first.
* If a charge call times out its outcome is unknown: retry with the same idempotency key (safe) or query the provider; compensation must send an idempotent void/refund with its own key.
* Timeouts: each non-terminal state has one (for example Pending 30 s, Reserved 60 s, Paid 10 minutes), enforced by a reaper reading the saga table. Expiry in a pre-pivot state triggers compensation; expiry post-pivot re-drives the step and raises an alert.
* Persist the new state and the outgoing command (outbox) in one transaction, before sending.
</details>

---

## Drill 13: Crash between effect and offset commit

A worker reads from a 3-partition topic, applies each message to Postgres (an `INSERT` into `ledger`), and commits offsets after every 500 messages (across all its partitions, one commit call). It is killed with SIGKILL at a uniformly random time within a commit cycle. Messages arrive in fixed ids in order per partition. (a) What happens on restart? (b) How many duplicate rows in the expected case? (c) If instead it commits offsets before processing each batch, what happens? (d) What exactly does the inbox change?

<details><summary>Answer</summary>

(a) The consumer resumes at the committed offsets. Every message processed since the last commit has its effect already in Postgres, and is delivered again: the effect is applied a second time. At-least-once.

(b) The crash happens on average halfway through a commit cycle, so about 250 messages (range 0-499) are redelivered and duplicated per crash. With 200 crashes during a run: about 50,000 duplicate rows. In general `crashes x commit_every / 2`.

(c) Commit before processing: committed offset runs ahead of work. After the crash the unprocessed rest of the batch is never delivered: about 250 messages lost per crash (at-most-once). No duplicates.

(d) With an inbox row inserted in the same transaction as the ledger row, a redelivered message hits `ON CONFLICT DO NOTHING` (0 rows affected), skips the effect and is acknowledged. The duplicates are still delivered (250 per crash) but have no effect: exactly-once effect. The cost is one extra index insert per message and a table that must be cleaned up.
</details>

---

## Drill 14: Broker outage with an outbox

The order service writes an outbox row per order at 400 orders/s and its relay can publish 3,000 rows/s when the broker is healthy. The broker is unreachable for 30 minutes. (a) What do users see? (b) Rows pending at the end of the outage? (c) Time to drain after recovery? (d) What would the naive (publish after commit) design have done? (e) Which alerts fire, and when?

<details><summary>Answer</summary>

(a) Nothing: `POST /orders` writes the order and the outbox row to Postgres and returns 202. Downstream steps are delayed for 30+ minutes (orders show `PENDING`).

(b) 400 x 1,800 = 720,000 pending rows (about 216 MB at 300 B).

(c) Drain rate = 3,000 - 400 = 2,600/s: 720,000 / 2,600 = 277 s, about 4.6 minutes. (If the relay's publish rate is only 600/s, drain takes 720,000 / 200 = 3,600 s: size the relay for catch-up, not for steady state.) Ordering per order id holds because rows are published in id order per aggregate.

(d) Publish after commit: each request after the broker goes down either fails after the publish timeout (users see errors, or worse, the commit already happened and the event is lost), or the service queues events in memory (lost on restart). After 30 minutes there are up to 720,000 orders with no event.

(e) Alerts: relay publish error rate (immediately), `outbox_pending` above a threshold (say 1,000 rows or oldest pending age above 30 s: within one minute), downstream consumer lag stops growing or is zero while orders flow (orders in `PENDING` older than the SLO). Also watch the disk of the order DB if the outage were days long.
</details>

---

## Drill 15: Rebalance storm

A consumer polls up to `max.poll.records = 500` messages, then processes them one by one at 150 ms each (a slow downstream call) before polling again. `max.poll.interval.ms` is 60,000. (a) What happens? (b) Why does it get worse? (c) Give three fixes and the safe `max.poll.records` for the existing processing time.

<details><summary>Answer</summary>

(a) One batch takes 500 x 0.15 = 75 s, longer than the 60 s limit. The coordinator considers the consumer dead (it did not call `poll()` in time), evicts it and rebalances; its partitions go to another member, and the uncommitted batch is redelivered there.

(b) The next consumer has the same batch and the same problem: it is evicted after 60 s, and the cycle repeats. Meanwhile nothing is committed (commit is after processing), so the group makes no progress, all members spend their time rejoining, and lag grows linearly. Eager rebalancing pauses the whole group each time. The downstream is also being hit with duplicate calls. This is the rebalance storm feedback loop.

(c) Fixes: (1) reduce `max.poll.records` so a batch finishes comfortably before the deadline: 60 s / 0.15 s = 400 messages is the hard limit; with a 2x safety margin choose 200 (30 s). (2) Move slow work to a worker pool while the polling thread keeps calling `poll()` (pausing partitions when the pool is full) and commit contiguous completions only. (3) Raise `max.poll.interval.ms` to a justified bound (e.g., 5 minutes) while also adding a per-call timeout of, say, 2 s on the downstream so one slow call cannot stretch a batch. Also use the cooperative protocol and static membership to shrink the pause of each rebalance.
</details>

---

## Drill 16: Reading lag graphs

For each pattern say what it indicates and the first thing you check. (a) Lag on all 12 partitions rises linearly after a deploy, committed offsets still move. (b) Lag on one partition is constant and non-zero; its committed offset is flat; the others are 0. (c) Lag oscillates between 0 and 50,000 every hour on the hour, returns to 0 within 10 minutes. (d) Lag is 0 everywhere, but orders are stuck in `PENDING`. (e) Lag is 0 and committed offsets of the whole group are flat, and the log end offset is flat too.

<details><summary>Answer</summary>

(a) Consumers got slower per message after the deploy (a regression, a slow dependency, a new synchronous call) or arrival rate increased: mu < lambda on every partition. Check per-message processing time, downstream latency, error and retry counts, producer rate.

(b) A stuck consumer or a poison message (or a hot key if the lag were growing). Constant lag plus a flat offset means nothing is moving on that partition. Check the consumer logs for the repeating exception at that offset; look at the record at the committed offset.

(c) A periodic batch producer (hourly job). Healthy if the drain time is within the SLO: backlog = burst size, drain time = backlog / (mu - lambda). Alert on time lag, not on offset lag.

(d) The consumers are caught up, so the problem is upstream of the topic: the outbox relay is not publishing (check `outbox_pending` and relay errors), the event was never written (a dual-write bug), the consumer ignores a message type, or messages were dead-lettered. Lag only measures what is in the topic.

(e) Either there is no traffic (idle system), or a producer is down. Compare with the expected request rate: a flat log end offset during business hours is an incident even though lag is 0.
</details>

---

## Drill 17: Sequence gaps in a polling relay

A relay polls `SELECT * FROM outbox WHERE id > :last_seen ORDER BY id LIMIT 100` and then sets `last_seen` to the highest id it published. Transaction T1 inserts an outbox row with id 100 and takes 2 s to commit (it does other work). Transaction T2 inserts id 101 and commits at once. (a) What is lost, and when? (b) Why does `bigserial` behave this way? (c) Give two fixes. (d) What is the failure mode of the fixes you would not choose?

<details><summary>Answer</summary>

(a) The relay polls after T2 commits and before T1 commits: it sees 101, publishes it, sets `last_seen = 101`. T1 commits 2 s later with id 100, but every later poll asks for `id > 101`: row 100 is never published. A permanently lost event.

(b) A sequence value is assigned at `INSERT` time (and `nextval` is not rolled back), not at commit time. Ids are unique and increasing in allocation order, not in commit order, so visibility order and id order differ.

(c) Fix 1: do not use a high-water mark: poll `WHERE published_at IS NULL ORDER BY id LIMIT 100` (with the partial index) and mark rows after publishing. Any row, regardless of when it becomes visible, is eventually selected. Fix 2: read in commit order: CDC from the write-ahead log (logical decoding), which delivers changes in commit order.

(d) Waiting a few seconds before trusting the high-water mark ("only publish rows older than 5 s") shrinks the window but does not close it: a transaction slower than the delay still loses events. Using `txid_current`/snapshot tricks (publish only rows whose transaction id is below the oldest running transaction, via `pg_snapshot_xmin(pg_current_snapshot())`) works but is subtle. With CDC the new failure mode is an inactive replication slot retaining WAL until the disk fills (monitor `pg_replication_slots`, set `max_slot_wal_keep_size`).
</details>

---

## Drill 18: Dead-lettering during a systemic failure

A consumer handles 1,000 msg/s and dead-letters a message after 3 failed attempts. The payment provider it calls is down for 90 s. (a) How many valid messages reach the DLQ with no breaker? (b) With a breaker that pauses consumption when more than 5% of the last 200 results are failures, how many messages dead-letter, and how quickly does it trip? (c) What happens to lag? (d) What must happen when the breaker closes again?

<details><summary>Answer</summary>

(a) Each message exhausts its attempts and is dead-lettered. If retries are quick (a few hundred milliseconds in total), throughput of failing messages stays near 1,000/s: 90 s x 1,000/s = 90,000 valid messages in the DLQ (fewer if backoff slows the failing consumer, but still every message processed during the outage). Each must later be redriven, and until then customers are stuck.

(b) The rule trips when failures exceed 5% of 200 = 10, i.e. at the 11th consecutive failure (about 11 messages, or 11 ms of traffic at 1,000/s plus retry time). Messages already failing at that point (at most a few dozen) may be dead-lettered or better, returned to the log (do not commit them) and retried after the pause. So the DLQ receives about 10-50 records instead of 90,000, and ideally 0 if the failed batch is not committed.

(c) Lag grows by 1,000/s during the outage: about 90,000 messages (plus probe traffic), well inside retention. After recovery it drains at mu - lambda (if mu = 3,000: 90,000 / 2,000 = 45 s).

(d) Half-open probing: after the pause, let a small number of messages through, close the breaker only after they succeed, and then resume at full rate (with jitter between consumers so that they do not all hit the recovering provider simultaneously). The DLQ depth alert must stay at 0 during the whole event, and a separate alert on "breaker open" tells humans why lag grows.
</details>
