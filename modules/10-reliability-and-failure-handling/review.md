# Module 10 review: reliability and failure handling

Part 1 is a closed-book self-check: answer each question in two or three sentences out loud or on paper, then open the answer. Mark a question as missed if you got the mechanism or the number wrong, not just the wording. Part 2 has four interview-style prompts; time yourself (35-45 minutes each) and score against the rubric. Section references are to `README.md`.

## Part 1. Self-check questions

### 1. What is the difference between a fault and a failure, and why does it matter for design?

<details><summary>Answer</summary>

A fault is a component deviating from its specification; a failure is the system deviating from its specification as seen by users. Fault tolerance is the engineering that prevents the former from becoming the latter. It matters because you cannot make faults rare enough, so the design question is "how far does each fault spread?" (blast radius), not "how do we prevent faults?" (section 2).
</details>

### 2. Why does availability above roughly 99.9% require automatic recovery?

<details><summary>Answer</summary>

99.9% allows 43.2 minutes per 30 days and 99.99% allows 4.32 minutes. A human-mediated recovery (page, acknowledge, diagnose, mitigate) takes tens of minutes, so one incident consumes the whole budget. Above about 99.9%, detection and mitigation (failover, breakers, automated rollback) must not wait for a person.
</details>

### 3. Three replicas at 99.9% each are quoted as 99.9999999%. Name four reasons the real number is lower.

<details><summary>Answer</summary>

(1) Failures are correlated (same code, deploy, config, certificate, dependency, rack). With 30% common-mode, two replicas give about 99.97%, not 99.9999%. (2) Failover takes time and can itself fail (4 failovers of 30 s per month cap availability near 99.995%). (3) Survivors need capacity: with three at 80% utilization, losing one pushes the others over 100%. (4) The control plane (deploy tooling, config distribution, DNS) is a shared fate dependency. Also acceptable: a shared downstream hard dependency caps the product regardless of replica count.
</details>

### 4. What is a burn rate, and how would you alert on it?

<details><summary>Answer</summary>

Burn rate = observed error ratio / (1 - SLO). Burn rate 1 consumes exactly the budget over the window. Alert on multiple windows: for example, 14.4x over 1 hour (2% of a 30-day budget) pages, 6x over 6 hours (5%) pages, 1x over 3 days (10%) opens a ticket, each paired with a short confirming window (about 1/12 of the long one) so the alert resets quickly once the problem is mitigated.
</details>

### 5. Why is a missing timeout worse than a long one, and what are the three timeouts you set?

<details><summary>Answer</summary>

No timeout is an unbounded wait on a machine you do not control: Linux's default SYN retry behavior gives about 127 s to a black-holed address, and many HTTP clients have no read timeout. At 100 req/s that holds 12,700 threads. The three: connect (hundreds of milliseconds in-region), per-attempt read (a multiple of the healthy p99.9), and total deadline (what the user will wait, covering all attempts).
</details>

### 6. How does deadline propagation work, and why send a relative budget?

<details><summary>Answer</summary>

Each hop receives the remaining budget, refuses to start if too little remains, and calls downstream with `min(local cap, remaining - reserve)`, passing on the new remainder. A relative budget avoids clock skew between machines (skew can be milliseconds to seconds); the cost is losing transit time, which is covered by the reserve. The effect: no orphaned work continues after the user has gone, which frees the capacity recovery needs.
</details>

### 7. State the four questions to ask before retrying, and what you do about overload signals.

<details><summary>Answer</summary>

Is the failure plausibly transient? Is the operation idempotent? Is there deadline left? Is the failure a symptom of overload? For overload signals (503 from admission control, 429, breaker open) do not retry against the same overloaded target; retry only to a different replica and within the budget, honoring `Retry-After`.
</details>

### 8. Derive the worst-case load multiplier of retries across tiers, and the bound with a budget.

<details><summary>Answer</summary>

With m = 1 + r attempts per tier and n hops, worst case m^n at the deepest tier; 3 attempts and 3 hops gives 27, 2 attempts and 5 hops gives 32. With a per-client retry budget of 10% of requests, each hop adds at most 10%, so 1.1^n: 1.33 for three hops. Cheaper still: retry at one layer only.
</details>

### 9. Why do you need jitter, and which variants exist?

<details><summary>Answer</summary>

Exponential backoff alone synchronizes clients that failed together; they retry in waves. Jitter spreads them. Full jitter: `uniform(0, min(cap, base x 2^n))`. Equal jitter: half fixed, half random. Decorrelated: `min(cap, uniform(base, prev x 3))`. Use full or decorrelated. Jitter also applies to cron schedules, TTLs, heartbeats and reconnects.
</details>

### 10. Describe the circuit-breaker state machine and the parameter you would be most worried about.

<details><summary>Answer</summary>

Closed -> Open when the failure ratio over at least `min_calls` calls reaches the threshold; Open -> Half-Open after the open duration; Half-Open -> Closed after N probe successes, back to Open on any probe failure. The window is reset on closing and late results in Open are ignored. Strong answers name one risk: too-low `min_calls` trips on noise; breaker per service rather than per host ejects good replicas; not counting slow calls as failures leaves it closed while threads pile up; an open breaker returning a retryable error triggers retries.
</details>

### 11. Size a bulkhead and explain what it protects.

<details><summary>Answer</summary>

Little's law: concurrency = rate x latency. 2,000 req/s at 50 ms needs 100; use about 1.5x, so 150 permits. If the dependency slows to 2 s, the bulkhead lets 150 / 2 = 75 req/s through and rejects the rest fast, so threads for other endpoints survive. A shared 500-thread pool would be exhausted in 0.25 s. The queue in front of a bulkhead must be small or absent, or it is just a queue.
</details>

### 12. Compare concurrency limits, token buckets, and CoDel-style queue-delay shedding as overload controls.

<details><summary>Answer</summary>

Concurrency limit: measures in-flight work, which tracks queue depth and self-corrects as latency rises (the default). Token bucket rate limit: good for fairness, quotas and abuse; blind to capacity and request cost, so a poor sole overload control. Queue-delay based (CoDel): sheds based on sojourn time exceeding a target (say 20-50 ms in a service), robust to variable service times. Also: shed early, reject cheaply, drop expired requests, prioritize by criticality, and answer 503 with `Retry-After`.
</details>

### 13. Explain a metastable failure using a FIFO queue, and the recovery playbook.

<details><summary>Answer</summary>

A spike builds a backlog; once the wait exceeds the client timeout, the server spends all capacity on responses nobody reads, and retries add load, so the system stays overloaded after the trigger is gone (example: capacity 1,000/s, load 900/s, a 10 s spike at 1,500/s leaves 5,000 queued: 5 s wait, 40 s of useless work). Playbook in order: stop the amplifier (retries off, breakers open), shed load well below capacity, drop expired work and purge queues, warm dependent state, scale only if new nodes will not cold-start into the same trap, ramp traffic back in steps.
</details>

### 14. Why is autoscaling not an overload defence?

<details><summary>Answer</summary>

Instances take tens of seconds to minutes (image pull, warm-up, health gates); the failure unfolds in seconds. New instances start cold and hit dependencies hard, often failing their health checks, and scaling on a dependency's failure adds load to it. Use headroom and shedding for the timescale of the problem; use autoscaling for the diurnal trend.
</details>

### 15. What belongs in liveness, readiness and deep health checks, and what goes wrong otherwise?

<details><summary>Answer</summary>

Liveness: process only, never dependencies (a database blip would restart the whole fleet). Readiness: local warm-up and local resources, maybe critical dependencies, with the load balancer failing open (panic threshold) if too many nodes are unready. Deep checks: out of band, for alerting, not ejection. Use hysteresis (3 failures to eject, 2 successes to restore) and passive outlier detection from the caller's view to catch gray failure.
</details>

### 16. What is a gray failure and why do active probes miss it?

<details><summary>Answer</summary>

A component that is partly broken while its own health checks pass, for example 2% packet loss, a disk with 300 ms stalls, or a node answering `/health` from a separate thread while its workers are wedged. The failure is differential observability: the checker and the application experience different things. A probe sees 98% success; three consecutive failures have probability 0.02^3. Caller-side outlier ejection (error and latency based, with an ejection cap) detects it.
</details>

### 17. How does shuffle sharding limit blast radius, and what does it require from clients?

<details><summary>Answer</summary>

Each customer gets k of N workers by deterministic hash. With N = 10 and k = 3 there are 120 combinations; one poison customer fully overlaps with 1/120 (0.83%) of others, versus 20% with 5 static shards. Clients must fail over across their k workers and keep per-worker breakers. It does not help against bugs triggered by every customer's input or aggregate load above total capacity.
</details>

### 18. Define RPO and RTO and map them to DR tiers.

<details><summary>Answer</summary>

RPO is tolerable data loss in time; RTO is tolerable time to restore. Backup/restore: hours and hours to a day. Pilot light: seconds to minutes RPO, tens of minutes to hours RTO. Warm standby: seconds and minutes. Active-active: near zero for both, at 2x+ cost, with data-conflict design and no protection from a bad deploy that ships to both regions. RTO is dominated by restore throughput (2 TB at 200 MB/s is 2.8 h before replay), which is why you run restore drills.
</details>

### 19. Why do replication and backups address different failures?

<details><summary>Answer</summary>

Replication protects against hardware and node loss, and faithfully replicates logical damage (a bad `DELETE`, corruption, a buggy writer). Versioned backups with WAL archiving (PITR) protect against logical damage. You need both, with backups in a separate blast radius (account, credentials) and restore drills with checksums.
</details>

### 20. Describe the idempotency-key protocol and its sharp edge.

<details><summary>Answer</summary>

The client generates a key per logical operation and reuses it across retries. The server stores (key, fingerprint, state, response) with a unique constraint, atomically with the effect when the same store is used. Same key and fingerprint returns the stored response (or "in progress"); same key with different fingerprint is rejected (422/409). Keys live longer than the retry horizon. Sharp edge: external side effects cannot be rolled back by your transaction, so pass the key downstream or use an outbox with stable message ids; otherwise a crash between effect and marking done duplicates it.
</details>

### 21. What distinguishes a chaos experiment from "breaking things"?

<details><summary>Answer</summary>

A measurable steady state defined by outputs (success ratio, p99), a hypothesis for control and experiment, real-world injection, an attempt to disprove, minimum blast radius with an automatic abort condition and a tested kill switch, and a hypothesis log comparing predictions to outcomes. A refuted hypothesis is the useful product; unmeasured experiments only create outages.
</details>

### 22. Why is "5 Whys" weak for incident analysis, and what replaces it?

<details><summary>Answer</summary>

It assumes a linear chain, stops where the investigator stops (often at a person), and yields a single root cause where there are several, each necessary and jointly sufficient. Use contributing-factors analysis: what made each factor possible, hard to detect, slow to recover, and what design would have made it impossible. Prefer actions that remove a class of failure (guard rails, staged rollout by default) over "be more careful", each with an owner, date and measurable outcome; track time to detect, mitigate and resolve separately.
</details>

## Part 2. Interview-style prompts

Time-box each to 35-45 minutes, speaking or writing as in an interview. Use numbers. State assumptions first. The same rubric below scores all four.

### Prompt 1. "Checkout slows down and then stays down."

A checkout service calls inventory, pricing and payments. A 90-second slowdown in inventory causes checkout to fail for 25 minutes, even after inventory has recovered. Explain mechanisms that could produce this, how you would confirm each from metrics, how you would mitigate during the incident, and what you would change so it cannot recur.

<details><summary>What a strong answer covers</summary>

Hypotheses: thread or connection pool exhaustion from a missing timeout or shared pool; retry amplification across tiers (`m^n`); metastable backlog with expired requests still served; breaker flapping or stuck open; health-check ejection spiral; cold caches after restart. Confirmations: in-flight and queue-depth per dependency, retried-request ratio, goodput versus throughput, deadline-exceeded counts, breaker state, time-in-open, ejection counts. Mitigation: stop the amplifier (retries off, open breakers), shed at the edge to well below capacity, drop expired work, ramp back 10% / 25% / 50% / 100%. Prevention: deadlines and expired-request dropping, bulkhead per dependency sized by Little's law, retry at one layer with a 10% budget and jitter, per-host breakers counting slow calls, fallbacks for inventory (stale availability) with a fail-open or fail-closed decision documented, game day to verify.
</details>

### Prompt 2. "Design the reliability story for a payments API at 99.99%."

The API creates payments through an external processor. Clients retry. Express the SLO, the dependency math, the idempotency design, failure handling, DR choices and how you would prove it works.

<details><summary>What a strong answer covers</summary>

SLO as a request-based SLI at the edge with a latency component; error budget (4.32 min or 0.01% of requests per 30 days) and policy. Dependency math: processor availability caps you unless masked (queue-and-promise with status API, second processor, or accept degraded modes). Idempotency keys end to end, fingerprint check, unique constraint, outbox and downstream key. Retries at one layer with budget; no retry on overload signals; deadline propagation. Redundancy across AZs with N-1 capacity (max 66.7% utilization with three AZs), automatic failover with fencing, RPO near 0 (synchronous commit to a second AZ and its cost), regional DR tier tied to RTO, PITR for logical errors. Deployment safety: canary, flags, expand/migrate/contract. Proof: chaos experiments with hypotheses, restore drills, game day, burn-rate alerts. Explicitly states no human in the recovery path at 99.99%.
</details>

### Prompt 3. "A cache fleet restart took the database down."

After a planned restart of all cache nodes, the primary database saturated and the site was down for 40 minutes. Explain the dynamics and redesign the system and the procedure.

<details><summary>What a strong answer covers</summary>

Cold cache means a hit ratio near 0, and miss traffic equals total traffic; if the database handles only 10-20% of it, the cache never refills (a sustaining effect: metastable). Stampede on hot keys (single-flight, TTL jitter, stale-while-revalidate), reconnect storm (pooler, jittered backoff), retries on database timeouts. Mitigations during the incident: shed to below database capacity, serve stale or degraded pages, warm hot keys first, readmit in steps. Design: rolling restart one node at a time with a warm-up gate, replicas of cache shards, consistent hashing to limit remapping, admission limits to the database, bulkhead for cache-miss traffic, capacity plan that states the maximum miss rate the database can take. Procedure: restart rehearsal in staging with production traffic shape, abort conditions on database saturation.
</details>

### Prompt 4. "Review this postmortem and the DR plan."

You are given: "Root cause: a developer ran a migration at peak. We will ban peak migrations. DR: we replicate to a second region, so we are covered." Critique both and propose improvements.

<details><summary>What a strong answer covers</summary>

Postmortem: contributing factors (migration took a lock and queued all queries behind it; no `lock_timeout`; no migration review for lock behavior; no staged environment at production scale; slow detection and mitigation) and actions that remove a class of failure (migration tooling with enforced `lock_timeout`, expand/migrate/contract, online index builds, automatic cancel). "Ban peak migrations" removes no hazard; it moves it. DR: replication copies logical damage, so PITR and versioned immutable backups in a separate account are required; RPO is replication lag; RTO depends on promotion, capacity and quota in the second region and has never been tested; need fencing, a restore drill with checksums, and an explicit RPO/RTO from the business. Active-active versus pilot light chosen by the cost of downtime.
</details>

### Scoring rubric (apply to each prompt, 20 points)

| Criterion | 0-1 (weak) | 2-3 (adequate) | 4-5 (strong) | Points |
|---|---|---|---|---|
| Clarifies and quantifies | jumps to a solution, no numbers | asks for the SLO or load, uses some numbers | states assumptions, derives budgets, concurrency, multipliers and capacity with units | 5 |
| Mechanism depth | lists pattern names | explains what each pattern does | explains how defences interact and fail (retries x tiers, breaker plus retry, shedder cost) | 5 |
| Failure analysis and mitigation order | one cause, no incident response | several causes, generic mitigations | contributing factors, confirming metrics, mitigation ordered by speed and safety, ramped recovery | 5 |
| Prevention and proof | "add monitoring" | named design changes | design changes plus experiments with hypotheses, abort conditions, drills and owners | 5 |

Scores: 16-20 staff-level, 12-15 senior, 8-11 mid-level (revisit sections 6, 8, 9, 18), under 8 repeat the labs for the weak areas. Penalties of 2 points each for: retries at every layer, a health check that calls the database used for liveness, unbounded queues, "exactly-once" asserted without idempotency, DR claimed without an RPO/RTO or a tested restore.
