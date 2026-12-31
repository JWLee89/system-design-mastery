# Module 15a review: self-check and interview prompts

Answer from memory first. Score each question 2 (complete, no peeking), 1 (right idea, missing mechanism or number), 0. There are 20 questions (40 points);
below 30 means rereading the named README sections.

## Part A: Self-check questions

**1. Why is collision handling a hot path in a 7-character base62 shortener, and what are the allocation options?** [2.2, 2.6]
<details><summary>Answer</summary>
After 5 years at 100M creates/day the space (62^7 = 3.52 x 10^12) is 5.2% occupied, so about 5% of random draws collide at the end. Options: hash plus
conditional insert with retry (stateless, collision rate equals occupancy); counter plus keyed bijection (no collisions, needs a leased allocator, must hide
sequence); pre-generated random pool (zero retries, needs a pool service); random plus conditional insert (simplest). Uniqueness must be enforced by the store
(unique key), not by probability.
</details>

**2. 301 or 302 for analytics-bearing redirects?** [2.3]
<details><summary>Answer</summary>
302 (or 307). 301 is cacheable indefinitely by browsers and intermediaries: repeat clicks never reach you (undercounted analytics) and you cannot revoke the link for
clients that cached it. Use a short explicit `Cache-Control` only if you accept some undercount.
</details>

**3. How do you keep the redirect path independent of analytics?** [2.5, 2.6]
<details><summary>Answer</summary>
Click events go on a bounded in-memory queue, batched to Kafka keyed by code; if Kafka is down, drop-oldest or spool locally; redirects never wait on it. Aggregators emit rollups; at-least-once
means dedupe by event id or accept small inflation; uniques use HyperLogLog. A viral code is one partition, so salt the key for the top-N hot codes.
</details>

**4. Describe the cache failure modes of the shortener and their mitigations.** [2.6, 2.7]
<details><summary>Answer</summary>
Stampede on expiry of a hot code (single-flight and TTL jitter); scanner traffic for non-existent codes (negative cache 30-60 s, Bloom filter at scale); hot key on one Redis shard (per-process L1 with 1-5 s TTL);
total cache loss (DB reads jump 1/miss_ratio: admission control, warm-up). The L1 TTL bounds how long a blocked link keeps redirecting.
</details>

**5. Why must the limiter check-and-decrement be atomic, and how is it done?** [3.6]
<details><summary>Answer</summary>
A read then write over two round trips lets two gateways read the same token and both consume it (over-admission). Use a Redis Lua script (executed atomically)
that refills from elapsed time, compares to cost, and decrements, with `PEXPIRE` equal to the time to refill from empty. Use the server's clock, not clients'.
</details>

**6. Compare fixed window, sliding window log, sliding window counter, token bucket and GCRA.** [3.6]
<details><summary>Answer</summary>
Fixed window: cheap but admits up to 2x at boundaries. Sliding log: exact, O(limit) memory. Sliding counter: two ints, approximate (assumes even distribution). Token bucket: burst B at long-run rate R, the default.
GCRA: equivalent to token bucket with one timestamp per key (theoretical arrival time). Leaky bucket as a queue smooths output and adds latency.
</details>

**7. How do local leases reduce central load and what is the error bound?** [3.6]
<details><summary>Answer</summary>
Each node leases `k` tokens (short TTL) and serves locally. Worst-case over-admission is `nodes x k`. Use leases for heavy keys where `k` can be a small fraction of the burst; light keys check centrally
(for 100/s with 20 nodes the required `k` is below one token).
</details>

**8. Fail-open or fail-closed for a limiter?** [3.6]
<details><summary>Answer</summary>
A per-rule decision. Fail-open preserves availability but an outage of the limiter is an outage of limiting; fail-closed protects abuse-sensitive rules (login attempts) but turns a limiter bug into an outage.
Add a local fallback limiter at `rate/nodes` so the degraded mode is approximate, not absent. Return `Retry-After` with jitter and charge retries.
</details>

**9. Why does R+W>N not give linearizability? Give the three counter-examples.** [4.6]
<details><summary>Answer</summary>
(1) A failed write that reached fewer than W replicas leaves a value that later reads may or may not return, so reads can go back in time. (2) Sloppy quorums place writes on stand-in nodes outside the preference
list, so overlap is lost until hinted handoff completes. (3) Concurrent writers each reach different W-sets with no total order. Linearizability needs consensus or a single leader per key.
</details>

**10. Vector clocks, LWW and CRDTs: when and what fails?** [4.6]
<details><summary>Answer</summary>
Vector clocks detect concurrency and return siblings for application merge (shopping cart union resurrects deleted items). LWW is simple but silently loses concurrent writes and trusts clocks (a fast clock wins everything;
a delete with a lower timestamp than a re-add is lost). CRDTs define a merge per data type (counters, sets) so replicas converge without application logic, at the cost of the data-type restriction.
</details>

**11. What is the zombie data problem and how is it prevented?** [4.6]
<details><summary>Answer</summary>
If a replica missed a delete and returns after the tombstones were garbage collected, anti-entropy copies the deleted value back to the others. Keep tombstones longer than the maximum replica downtime plus repair
interval (Cassandra's `gc_grace_seconds` default 10 days) and run repair within that window.
</details>

**12. Why hybrid fan-out for a feed, beyond "celebrities are big"?** [5.6]
<details><summary>Answer</summary>
For one celebrity post push costs F writes and pull costs one lookup per follower read; the op counts can be comparable. The real reasons: burstiness (50M writes land at once and delay everyone else's fan-out),
cacheability (one hot list served from memory), and wasted work (push pays for inactive followers). Choose the threshold where a single post's fan-out exceeds what the worker pool can absorb within the visibility SLO.
</details>

**13. Why is pure pull's tail latency bad?** [5.9]
<details><summary>Answer</summary>
A read merging K=200 lookups each with p99 5 ms sees at least one tail lookup with probability `1 - 0.99^200 = 86.6%`, so the median read is a tail event. Hence cap K, cache, or hedge.
</details>

**14. How does chat guarantee per-conversation ordering, and why not timestamps?** [6]
<details><summary>Answer</summary>
A single owner (lease plus fencing epoch) assigns a per-conversation `seq`, persists it, and acks the sender; clients sync with `after_seq`. Timestamps from different clients and servers skew and tie. Without
fencing, two owners fork the sequence.
</details>

**15. Why watermarks for receipts, and what does presence cost?** [6]
<details><summary>Answer</summary>
Per-message per-recipient rows cost O(messages x members); `delivered_upto` and `read_upto` per membership are two integers, coalesced. Presence costs heartbeats (30M connections at 30 s is 1M/s):
batch per gateway and refresh TTL keys in bulk; fan out presence changes only to online interested parties, never to all contacts.
</details>

**16. What goes wrong with one notification queue, and what is the invariant to test?** [7]
<details><summary>Answer</summary>
Head-of-line blocking: an OTP waits behind a 50M-push campaign (41 minutes at 20k/s). Use separate queues and worker pools per priority with reserved capacity, pacing for bulk, provider-aware rate limits, breakers
with failover. Invariant: accepted = delivered + dead-lettered + suppressed.
</details>

**17. Can you offer exactly-once delivery to an SMS provider?** [7]
<details><summary>Answer</summary>
Not without provider-side idempotency: after the provider accepted but before your ack, a crash causes redelivery. Offer at-least-once with a dedup key; dedup on intake via atomic set-if-absent with a TTL
longer than the retry horizon; document the residual window.
</details>

**18. List five clock failure modes for a Snowflake generator and the policy for each.** [8]
<details><summary>Answer</summary>
Backward step (wait out small regressions, refuse large ones with a metric); restart within the same ms (persist last timestamp or wait); NTP slew/jump forward (burns range, harmless); duplicate worker id
(lease with fencing); sequence exhaustion within one ms (wait to the next ms); VM pause longer than lease (stop issuing).
</details>

**19. 41-bit time, 10-bit worker, 12-bit sequence: what are the capacities, and how does UUIDv7 differ?** [8]
<details><summary>Answer</summary>
2^41 ms = 69.7 years; 1,024 workers; 4,096 IDs/ms/worker (4.096M/s). UUIDv7 is 128 bits: 48-bit Unix ms, version and variant bits, 74 random bits per ms; no worker coordination; the collision probability
is negligible (about n^2/2^75 within one ms); larger index entries but k-sorted like Snowflake.
</details>

**20. Name four cross-cutting patterns in the seven designs.** [9]
<details><summary>Answer</summary>
Idempotency keys with a documented window; async off the critical path; skew means uniform hashing balances keys not load; bound everything (queues, timelines, retries); push versus pull by the distribution tail;
leases with fencing for any ownership claim; state is a cache unless it is the source of truth; explicit fail-open or fail-closed per dependency.
</details>

---

## Part B: Interview prompts and scoring

Time-box 45 minutes each. Use the 100-point rubric of README section 1 (requirements 10, estimation 15, API and data model 15, architecture 15, deep dives 20, failure
analysis 15, trade-offs and evolution 10). 70 is competent, 85 is staff-level. Deduct automatically for unquantified claims and for any component with no failure story.

**Prompt 1: Design a URL shortener with analytics** at 100M creates/day, p99 redirect under 50 ms. Variation: links must be revocable within 1 s.
**Prompt 2: Design a distributed rate limiter** for an API gateway at 500k checks/s with a 2 ms budget, per-tenant rules. Variation: a tenant at 200k/s on one key.
**Prompt 3: Design a news feed** for 300M DAU with celebrities at 50M followers. Variation: ranked feed.
**Prompt 4: Design a chat system** with groups, receipts, presence and offline push. Variation: 10,000-member channels.

Also practice on your own: key-value store (Dynamo), notification system, unique ID generator.

Scoring guide per prompt (full marks require):

| Prompt | Estimation anchor | Must-have deep dives | Fatal omissions |
|---|---|---|---|
| 1 | 1,157 creates/s, 115.7k redirects/s avg, 55 TB over 5 years, 5.2% occupancy | Code allocation with the collision argument; 302 reasoning; cache stampede and negative cache; analytics isolated from redirects | Sequential enumerable codes; sync analytics write |
| 2 | 500k/s, ~10-17 Redis shards at 50% utilization, memory trivial | Atomic Lua; algorithm choice with boundary burst; leases and error bound; explicit fail mode | Read-modify-write race; no fail-mode decision |
| 3 | 115k/s avg and 347k/s peak push inserts; timeline cache memory; celebrity 50M fan-out time | Hybrid threshold with reasoning; cold start and cache-loss herd; read-time deletes; cursor pagination | Push-for-everyone; offset pagination; tail latency ignored |
| 4 | 30M connections, 120 gateways, 1M heartbeats/s, 290 TB/year | Per-conversation sequencer with fencing; watermark receipts; reconnect storms with jitter; presence TTL | Timestamp ordering; per-message receipt rows; single owner without fencing |

Interviewer hints: ask "what is your single hard problem?" in each; ask "what happens when this component is slow rather than down?"; ask for the number that forced each box. Record your score and the
two weakest dimensions; repeat the weakest drill from `drills.md` before the next attempt.
