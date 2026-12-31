# Module 08 review: self-check questions and interview prompts

Part 1 has 22 self-check questions. Answer each in writing, in your own words, before opening the answer. If your answer lacks a number, a mechanism or a failure case that the model answer has, you have not got it yet; reread the lesson section given in brackets. Part 2 has four interview-style prompts with a scoring rubric. Time-box each prompt to 40-45 minutes and score yourself honestly (or have someone else do it).

---

## Part 1: Self-check questions

### Q1. In one sentence each: what does a queue distribute and what does a log distribute? What is the underlying difference in state? [section 2]

<details><summary>Answer</summary>

A queue distributes work (each message goes to one consumer and disappears once acknowledged); a log distributes facts (every consumer group sees every record, in order, and can re-read it). The difference is where processing state lives: in a queue the broker tracks per-message state (ready, in flight, acked); in a log the broker is an immutable append-only sequence with offsets and each consumer group tracks only a position per partition. Consequences: logs support replay, many independent readers and long retention; queues support per-message delay, priority, selective retry and unlimited competing consumers.
</details>

### Q2. Why can exactly-once delivery not exist in general, and what is achievable instead? [section 7.1]

<details><summary>Answer</summary>

A sender that times out waiting for an ack cannot distinguish "message lost" from "message arrived and the ack was lost" (the Two Generals problem). It must either retry (risking a duplicate) or not retry (risking loss). What is achievable is exactly-once effect: at-least-once delivery combined with idempotent or atomic processing, so the observable state is as if each message had been processed once. Mechanisms: idempotent producer (dedup of producer retries within a session, per partition), transactions (atomic read-process-write among Kafka topics), and idempotent consumer (dedup key stored in the same transaction as the effect).
</details>

### Q3. What does Kafka's idempotent producer deduplicate, and what does it not? [section 7.1]

<details><summary>Answer</summary>

It deduplicates retries of the same batch by the same producer instance to the same partition, using a producer id and a per-partition sequence number checked by the partition leader (and it keeps order across retries up to 5 in-flight requests). It does not deduplicate: a restarted producer with a new producer id that resends from application state, duplicates across partitions, or the same business event produced twice by buggy code. It also does nothing for the consumer's side effects.
</details>

### Q4. A service consumes from Kafka and writes rows to Postgres. A colleague says "we enabled Kafka exactly-once, so duplicates are impossible". What is wrong? [sections 7.1, 7.2]

<details><summary>Answer</summary>

Kafka transactions atomically commit writes to Kafka topics and consumer offsets. The Postgres write is outside the transaction coordinator, so "write to Postgres, then commit the offset" is a dual write with a crash window: the row is written, the process dies, the offset was not committed, and the message is redelivered and written again. The fix is consumer-side: record the message id (or `(partition, offset)` when ordering and producer duplicates allow) in the same Postgres transaction as the effect, with a unique constraint, or make the write naturally idempotent (upsert).
</details>

### Q5. Offsets: what does the committed offset mean, and what are the failure modes of committing before versus after processing? What is wrong with auto-commit? [section 6.1]

<details><summary>Answer</summary>

By convention the committed offset is the offset of the next record to read (last processed + 1); an off-by-one gives a duplicate or a skipped record. Commit before processing: a crash after the commit loses the rest of the fetched batch (at-most-once). Commit after processing: a crash between effect and commit redelivers (at-least-once, the safe baseline). Auto-commit commits positions returned by poll on a timer (5 s default in the Java client), regardless of whether the application finished processing them, so a crash can skip unprocessed records, and with processing in other threads it breaks the guarantee entirely. Disable it for anything with side effects and commit after the effect is durable.
</details>

### Q6. What exactly does "ordering" mean in a partitioned log, and name three ways it is lost in practice. [section 5]

<details><summary>Answer</summary>

Order is guaranteed only within a partition, so in practice per key (all events of one entity hash to one partition). It is lost by: (1) retries through a retry topic or DLQ while later messages of the same key proceed (the failed one is processed later); (2) parallel handling inside a consumer (a thread pool completes out of order) unless sharded by key; (3) changing the partition count, which remaps `hash(key) mod P`, so old and new events of one key are in different partitions; also (4) multiple producers for one key (no happens-before between them), and (5) producer retries without idempotence and with more than one in-flight request.
</details>

### Q7. How many consumers in a group can usefully process a topic with 12 partitions? What limits the throughput of a single key? [sections 5.2, 5.3]

<details><summary>Answer</summary>

At most 12: each partition is read by exactly one member of the group, so additional members are idle. A single key's events are all in one partition, processed serially, so its maximum rate is 1 / (per-message service time): with 20 ms per message, 50 events/s per key, no matter how many consumers exist.
</details>

### Q8. One merchant generates 20% of traffic on a 12-partition topic. Quantify the problem and give two mitigations. [section 5.2]

<details><summary>Answer</summary>

The hot partition carries 0.2 + 0.8/12 = 26.7% of traffic versus a 8.3% mean: 3.2x. Its consumer saturates first, lag on that partition grows, and adding consumers does not help. Mitigations: salt the key (`merchant:(hash(event_id) mod 8)`) when per-merchant total order is not required, spreading the merchant over up to 8 partitions; fan out processing downstream of the consumer with a worker pool keyed by something finer than the merchant; or relax the requirement to ordering by version number at the sink. Each mitigation trades away strict per-key ordering.
</details>

### Q9. What triggers a consumer group rebalance, and what is the difference between `session.timeout.ms` and `max.poll.interval.ms`? [section 6.2]

<details><summary>Answer</summary>

Triggers: a member joins or leaves, a member is declared dead, topic metadata changes (partitions added), subscription changes. A member is declared dead by two independent clocks: `session.timeout.ms` (no heartbeats from the background heartbeat thread, process crash or freeze; 45 s default in recent Java clients) and `max.poll.interval.ms` (the application loop did not call `poll()` in time, 5 min default; the process is alive but processing is too slow). Mitigations for slow processing: smaller `max.poll.records`, bounded downstream timeouts, handing slow work to a pool while polling continues, cooperative-sticky assignment and static membership to shorten the disruption.
</details>

### Q10. What is a zombie consumer and how do you make its writes harmless? [section 6.2]

<details><summary>Answer</summary>

A consumer that the group has evicted (long GC pause, network partition, SIGSTOP) but that is still running and still writing side effects while the new owner of its partitions does the same. Committing offsets after processing does not prevent this. Fencing: carry a generation/epoch (the group generation id, or the transactional producer epoch) with every write, and have the sink reject writes from an older epoch (`UPDATE ... WHERE epoch <= $mine`), or use Kafka transactions where a new producer with the same `transactional.id` bumps the epoch and fences the old one.
</details>

### Q11. A consumer is down for longer than topic retention. What happens, what are the two possible outcomes, and what do you alert on? [section 6.3]

<details><summary>Answer</summary>

On restart the committed offset is below the earliest retained offset, so the fetch is out of range and the client applies `auto.offset.reset`: `earliest` silently reprocesses everything still retained (duplicates, with a big load spike), `latest` silently skips everything not yet consumed (loss). Either way the data between was lost. Alert on time-to-expiry of the oldest unprocessed record (`retention - age of record at committed offset`) rather than only on lag size, with a threshold that leaves on-call time to react; and choose the reset policy deliberately (often `none`, failing loudly).
</details>

### Q12. What does log compaction guarantee, and what does it not? What is a tombstone? [section 6.3]

<details><summary>Answer</summary>

Compaction keeps at least the latest record for every key, preserves offsets (gaps appear) and the order of the survivors, and lets a topic be replayed into the current state of a table with size proportional to the number of distinct keys. It does not guarantee that only one record per key is visible: the active segment is never compacted, so readers can still see multiple versions. It is not a key-value store (no read-by-key without consuming), and deletion is by tombstone: a record with a key and a null value, retained for `delete.retention.ms` (default 24 h) so that slow consumers observe the delete, then removed.
</details>

### Q13. List three lag metrics and say which one you would alert on and why. [section 10.1]

<details><summary>Answer</summary>

Offset lag (`log_end_offset - committed`), time lag (age of the oldest unprocessed record, `now - timestamp(record at committed offset)`), and lag trend (derivative of lag). Alert on time lag against the SLO (it is what users feel and is independent of message rate) together with trend (growing means mu < lambda, so the SLO will be broken), and on time until retention expiry. Offset lag alone is misleading: 100,000 messages is 2 s at 50,000 msg/s and 28 hours at 1 msg/s. Also check that committed offsets move: lag can be stable while a stuck consumer makes no progress if the producer is also idle.
</details>

### Q14. Where should backpressure be applied, and why not just make the queue bigger? [section 10, section 3.1]

<details><summary>Answer</summary>

At the edge, early and explicitly: reject new work (429/503 with `Retry-After`) or shed stale work, so that the user learns immediately and the system stays inside its latency budget. A bigger queue does not add capacity; if lambda >= mu the backlog grows without bound at (lambda - mu), converting overload into latency, then storage exhaustion, then loss when retention expires. For a bounded burst below the mean capacity a big buffer is exactly right (peak backlog (b - mu) x t); for sustained overload only more mu or shedding helps. The acceptable maximum wait is a product decision (a live price tick expires in seconds; a payment may not).
</details>

### Q15. Define full jitter and explain why exponential backoff without jitter still fails. What else must be true for retries to be safe? [section 9.1]

<details><summary>Answer</summary>

Full jitter: `sleep = uniform(0, min(cap, base x 2^attempt))`. Without jitter clients that failed together retry together (synchronized waves at base, 2 base, 4 base...), so a recovering dependency receives all of them at once and falls over again. Retries are safe only if the operation is idempotent (or has an idempotency key generated once, before the first attempt, by the originator), the failure is transient (timeouts, 503, resets; never 400s or validation errors), retries happen at one layer only (r^D amplification), total time is bounded by a deadline, and a retry budget (retries at most about 10% of first attempts) plus a circuit breaker stop retries when the dependency is clearly down.
</details>

### Q16. What belongs in a DLQ and what does not, and what turns it from a trash can into a tool? What is different about a systemic failure? [section 9.2]

<details><summary>Answer</summary>

Belongs: poison messages (deterministic failure: malformed, schema mismatch, bug) and transient failures that exhausted retries. Does not belong: business rejections (insufficient funds), which are normal domain events. A DLQ becomes a tool with: provenance on every record (original topic, partition, offset, error, attempts, consumer version, raw bytes), an alert on depth above 0 or rate, inspection tooling, a tested redrive path that is idempotent, retention longer than response time, and an owner. A systemic failure (the downstream is down: many valid messages fail) must not dead-letter: a breaker (for example more than 5% of the last 200 results failing) pauses consumption so lag grows instead; otherwise the DLQ fills with valid messages that all need redriving.
</details>

### Q17. How do you choose a visibility timeout (lease), and what are the costs of getting it wrong in each direction? [section 11.1]

<details><summary>Answer</summary>

Too short: slow but healthy jobs are re-delivered while still running, so duplicates (if p99 job time is 40 s and the lease is 30 s, at least ~1% of jobs run twice). Too long: after a worker crash the job is invisible for the whole lease, so recovery latency equals the lease. Standard answer: a moderate lease (a small multiple of typical job time) extended by a heartbeat while the worker is demonstrably alive, with a hard maximum runtime so a wedged-but-heartbeating worker cannot hold a job forever, plus idempotent handlers because duplicates can never be fully excluded.
</details>

### Q18. Show the dual-write failure in both orders, and explain precisely what the transactional outbox changes and what it does not. [section 12]

<details><summary>Answer</summary>

Order A (commit, then publish): a crash in between leaves a committed order with no event: a lost event. Order B (publish, then commit): a commit failure or crash leaves an event for an order that does not exist: a phantom event. Publishing inside the transaction merely mixes the failures and holds locks across a network call; retrying does not help because the failure is a crash, not an exception. The outbox writes the event as a row in the same local transaction as the state change, so state and "intent to publish" are atomic. A relay publishes rows at-least-once (crash between publish and mark causes a duplicate). So the failure mode changes from "silently inconsistent" to "possibly duplicated", which consumers handle with an inbox. It does not give exactly-once by itself and it adds latency (the poll interval), a table to clean, and an extra process.
</details>

### Q19. Why is polling an outbox with `id > last_seen` wrong, and what are two correct alternatives? What is the operational risk of CDC? [section 12.2]

<details><summary>Answer</summary>

Sequence values are assigned at insert, not at commit, so a later id can commit before an earlier one; a poller that advances a high-water mark past the later id never sees the earlier row (lost event). Correct alternatives: poll `WHERE published_at IS NULL ORDER BY id` with a partial index (selects any row once visible), or read the write-ahead log with logical decoding (commit order, tens of ms). The risk of CDC: an inactive or slow replication slot makes Postgres retain WAL indefinitely, filling the disk; monitor `pg_replication_slots` and set `max_slot_wal_keep_size`. Also CDC straight off business tables leaks internal schema as a public contract: stream an outbox table instead.
</details>

### Q20. How long must inbox (dedup) records be retained? What happens if you choose less? [sections 8.2, 8.3]

<details><summary>Answer</summary>

At least the maximum possible redelivery delay: broker retention (if offsets can be reset or a replay tool exists), plus the producer retry horizon, plus the longest consumer outage you tolerate. If shorter, a late duplicate is processed as a new message: duplicate effect. Size it as rate x window x row size (2,500 msg/s x 48 h x 130 B is 56 GB), partition by day and drop old partitions instead of `DELETE`. Alternatives: store `(partition, last_applied_offset)` in the sink in the same transaction (no window, O(partitions) state) when consumption is in order and producers cannot duplicate; or add version checks (`WHERE version < $v`) that make stale duplicates harmless.
</details>

### Q21. Why do services avoid two-phase commit, and what does a saga give up in exchange? What is the pivot? [section 13]

<details><summary>Answer</summary>

2PC blocks: participants that have prepared hold locks until the coordinator decides, and a coordinator crash at the wrong moment leaves them stuck; availability is the product of all participants' availabilities (6 components at 99.9% give 99.4%); it adds round trips and fsyncs on the critical path; and it requires every participant (brokers, SaaS APIs, most NoSQL stores) to speak a common protocol. A saga replaces it with a sequence of local transactions with compensations. It gives up isolation: intermediate states are visible (a PENDING order, stock reserved for an order that will be cancelled), compensations are semantic, not rollbacks (a refund, not an un-charge), and every step must be idempotent and retryable. The pivot is the point of no return: steps before it have compensations; steps after it are retried until they succeed. Put the hard-to-compensate step last before the pivot, e.g. reserve stock, then charge, then ship.
</details>

### Q22. Choreography or orchestration for a five-step order pipeline with compensation and timeouts? Defend it. [section 13.2]

<details><summary>Answer</summary>

Orchestration (a durable saga state machine owned by the order service). With more than about three steps, compensation paths and timeouts, the control flow is business logic that should live in one place where it can be read, tested and observed (you can query "which orders are in state X for more than N seconds"). Choreography spreads the flow across handlers, hides cyclic dependencies, and makes a missing reply hard to detect (no one owns the timeout). Risks of orchestration: a god service (keep it to coordination, not domain logic) and the need for its state to be durable (persist state and the next command atomically through the outbox). Choreography is fine for two or three independent reactions (send an email when an order is placed).
</details>

---

## Part 2: Interview-style prompts

Time: 40-45 minutes each, whiteboard or document. Speak or write as if to a skeptical senior interviewer. Use numbers.

### Prompt A: Notification system

"Design the notification system for a marketplace: order confirmations, shipping updates, and marketing, by email, SMS and push, to 30 million users, with a peak of 20,000 notifications per second. Transactional ones should be delivered within 30 seconds at p99; marketing can be late by hours but must never starve transactional traffic. A provider outage must not lose messages, and a user must never get the same notification twice."

### Prompt B: Order pipeline correctness

"Orders flow from checkout through payment, inventory and shipping, owned by four teams with four databases. Last quarter there were double charges, orders charged but never shipped, and stock reserved for cancelled orders. Redesign the pipeline so that this cannot happen, show how you would prove it, and tell me what you will not be able to guarantee."

### Prompt C: Event backbone and lag incident

"Your company runs an event log with 200 topics. Overnight a downstream service's consumer lag grows from 0 to 40 million messages and the on-call has paged you. Walk me through the diagnosis in order, the options for recovery and their risks, and what you would change afterwards so that this does not recur. Then design the sizing: the topic has 36 partitions, 15,000 msg/s average and 60,000 msg/s at peak."

### Prompt D: Ordering, partitions and a migration

"A topic `account-events` has 8 partitions keyed by account id and has grown to 3 TB with 14 days of retention. One enterprise customer generates 30% of the events, and consumers fall behind for that partition. Product also wants per-account ordering guarantees to be preserved, and the topic must go to 64 partitions. Describe what you would do, including the migration with no loss or reordering of per-account events."

### Scoring rubric

Score each criterion 0-4 for each prompt (0 = absent, 1 = mentioned without substance, 2 = adequate but with gaps, 3 = strong, 4 = staff level: quantified, with failure cases and alternatives). Maximum 40 per prompt. 32+ is a strong pass, 24-31 a pass, below 24 repeat the relevant lesson sections and the drills.

| Criterion | 0-1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Requirements and estimation | Dives into components; no numbers | Rates and sizes stated, partly derived | Derives rate, storage, partitions/consumers; states assumptions | Also gives sensitivity ("if 3x higher, X breaks"), peak vs average, catch-up time |
| Delivery semantics and idempotency | "Exactly-once" asserted | At-least-once named; idempotency key mentioned | Where the key is generated, where it is stored (same transaction), window sizing | Also names Two Generals, boundaries of Kafka EOS, late-duplicate handling, versioning for stale messages |
| Atomicity between state and events | Dual write ignored | Outbox named | Outbox plus inbox, relay semantics, ordering per aggregate | Also sequence-gap pitfall, CDC trade-offs and slot risk, cleanup and relay catch-up capacity |
| Ordering and partitioning | "Kafka keeps order" | Key by entity | Partition count derivation, hot keys and salting cost, retry effect on order | Also repartitioning consequences and a migration plan; consumer-side ordering pitfalls |
| Failure handling | Happy path only | Retries and a DLQ | Backoff with jitter, bounded attempts, poison vs systemic, rebalances, zombies, retention expiry | Also retry budgets, breaker-driven pause, redrive runbook, game-day tests |
| Backpressure, lag and capacity | Not discussed | Queues "absorb load" | mu, lambda, rho, burst and drain arithmetic, lag alerts | Also time-lag SLOs, shedding policy, provisioning for catch-up, priority lanes isolation |
| Distributed consistency (saga) | Distributed transaction assumed | Saga named | Compensations, pivot, orchestration vs choreography with reason, timeouts | Also lack of isolation anomalies and semantic locks, audit/auditor, manual-intervention path |
| Operability and verification | None | Metrics mentioned | Concrete metrics, alerts with thresholds, correlation ids | Also the end-state auditor idea, chaos tests, runbooks, what is deliberately not guaranteed |
| Trade-offs | One option presented | Alternatives listed | Options compared against requirements with numbers | Names what would make you change the decision |
| Communication | Rambling | Structured | Clear diagrams and walk-through of failure paths | Prioritizes, time-boxes, checks assumptions with the interviewer |

### Model outlines (check yours against these after scoring)

**Prompt A.** Separate transactional and marketing paths: different topics (or queues), different consumer pools, and a rate limit on marketing so it cannot starve the other (isolation beats priority). Producers write `NotificationRequested` with a deterministic id (`user:event:channel`) through an outbox; a dispatcher consumer per channel applies preferences, templates and provider calls. Idempotency: the provider call carries the same key (if the provider supports it) and the dispatcher records "intent to send, id=X" before the call and the result after; accept the rare duplicate window and say so ("never twice" cannot be absolute with email, only minimized). Sizing: 20,000/s peak; per-channel provider rate limits are the real mu; backlog arithmetic for a provider outage (for example 40 minutes x 5,000/s = 12 million messages; need retention and drain capacity, mu - lambda); retries with full jitter, breaker per provider, failover to a second provider. Lag SLO: p99 under 30 s on the transactional topic with time-lag alerts; dedicated consumers so a marketing burst cannot interfere. Partition key by user for per-user ordering; DLQ with redrive; user-level rate caps. Not guaranteed: exactly one delivery on SMS/email with at-least-once providers.

**Prompt B.** Orchestrated saga with reserve, charge (pivot), ship, notify; orders have an idempotency key from the client; outbox in every service; inbox in every consumer; compensations (release, refund) idempotent and retried until acknowledged; timeouts and a reaper; DLQ and breaker. Proof: an end-state auditor over per-service ledgers (no lost, duplicated or inconsistent orders; stock and money conservation), chaos testing with fault injection and kill -9, a negative control. Not guaranteed: isolation during the saga (users can see PENDING), instantaneous consistency, exactly-once delivery to third parties without provider idempotency keys, no human intervention ever (a manual queue for failed compensations).

**Prompt C.** Triage: (1) which partitions (all or one), (2) are committed offsets moving, (3) rebalance rate and group state, (4) producer rate change, (5) per-message latency regression (deploy), (6) downstream latency/errors, (7) poison message (flat offset), (8) hot key. Mitigate in order of safety: roll back a bad deploy; scale consumers up to the partition count; pause and fix a poison message with DLQ skip; raise capacity or temporarily shed non-critical work; watch retention time-to-expiry (40 million messages at 15,000/s average is 44 minutes of production; compute the drain at mu - lambda and compare with the retention). Sizing: 60,000 msg/s peak over 36 partitions is 1,667 msg/s per partition; if one consumer handles 2,000/s then peak utilization is 83% (too high); aim for 60-70%, so either faster handling (batching) or more partitions (60,000 / (2,000 x 0.7) = 43 at 70%, 50 at 60%); catch-up arithmetic for a 1-hour outage at 15,000/s: 54 million messages, at mu = 40,000/s drains in 54e6 / 25,000 = 2,160 s = 36 min. Afterwards: lag time alerts, load-test of catch-up, DLQ and breaker, partition headroom, runbook.

**Prompt D.** Hot key analysis (30% of events on one partition of 8: that partition carries 0.3 + 0.7/8 = 38.75% of traffic versus 12.5% mean: 3.1x). Options for the hot account: keep per-account order but parallelize downstream by a finer key if the invariant allows (per-entity within account), or version numbers at the sink. Migration to 64 partitions: increasing partitions in place remaps keys (hash mod 8 becomes hash mod 64; a key stays in its old partition number only if h mod 64 < 8, probability 8/64 = 1/8, so about 7/8 of the accounts move), so per-account order breaks at the boundary. Do instead: create `account-events-v2` with 64 partitions, dual-write via the outbox (or a bridge consumer copying in order per key, offsets mapped), cut consumers over by account range or by draining v1 completely before switching each consumer group (stop old at a marker offset, start new at the marker), keep retention until verified (checksums of per-account sequences), then remove v1. Not guaranteed during dual consumption unless the cutover is per consumer group with a drain barrier.
