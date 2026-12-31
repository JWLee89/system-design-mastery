# Module 07 review: Load balancing and traffic management

Run this after the labs and the project. Part A is 22 self-check questions: answer aloud or in writing first, then open the answer. Part B is four interview-style prompts
with a scoring rubric; do them out loud, timed, with a whiteboard or blank page. Section numbers refer to `README.md` ("L-x").

## Part A: Self-check questions

### A1. L4 versus L7

Name three things an L7 balancer can do that an L4 balancer cannot, and the situation in which L4 balancing of an HTTP/2 or gRPC service goes wrong.

<details><summary>Answer</summary>

L7 can route per request on host/path/header, retry a failed request on another backend (after inspecting the response status), rate limit per client or API key, terminate TLS and inspect or rewrite headers, and emit per-request metrics (status, latency) that feed health and canary decisions. L4 sees only
the connection (5-tuple, bytes) and picks a backend once per connection. With HTTP/2 or gRPC, one client opens one long-lived connection and multiplexes thousands of streams on it, so L4 pins all that traffic to one backend for the connection's life: with 10 replicas one is at 90% CPU and nine are idle, and it worsens after deploys. Fixes: L7 balancing of streams, client-side
balancing over a headless service, or server-side `MAX_CONNECTION_AGE` with GOAWAY so clients reconnect (L-3).
</details>

### A2. The round robin ceiling

Four backends, capacities 400, 400, 400 and 80 rps. What is round robin's maximum lossless throughput, the sum of capacities, and what does leastconn converge to for the slow backend's share?

<details><summary>Answer</summary>

Round robin gives each backend lambda/4, so the 80 rps backend limits the fleet to 4 x 80 = **320 rps**. Sum of capacities **1,280 rps**. Least connections equalizes in-flight counts, so rates are proportional to capacity (1/service time): the slow backend's share is 80/1,280 = **6.25%**. Rule: round robin capacity is n x the weakest backend, load-aware
algorithms reach the sum (L-4.3).
</details>

### A3. Why two choices?

State what balls-into-bins says about random versus two-choice placement, and give two operational reasons p2c is preferred over join-shortest-queue in a fleet of balancer instances.

<details><summary>Answer</summary>

Throwing n balls into n bins uniformly gives a maximum load of Theta(ln n / ln ln n); choosing the less loaded of two random bins gives ln ln n / ln 2 + O(1): an exponential improvement (Azar, Broder, Karlin, Upfal). A third choice improves only constants. Operationally: (1) p2c reads just two backends' state (O(1), local) where JSQ needs
all n; (2) with stale or local information, JSQ makes every balancer pick the same apparent minimum, so that backend spikes (herding; Mitzenmacher's "How Useful Is Old Information?"), whereas p2c's randomness spreads the herd across pairs. In a simulation (Lab 5) JSQ with snapshots 1 service time old went from mean sojourn about 2.1 to about 5, p2c from about 3.2 to about 3.5.
</details>

### A4. Queueing numbers

At utilization 0.9 what are mean sojourn times (in service times) for M/M/1, M/M/4, M/M/8? What does this say about pooled versus partitioned queues?

<details><summary>Answer</summary>

M/M/1: 1/(1 - 0.9) = **10.0**; M/M/4: **2.97**; M/M/8: **1.88** (Erlang C; M/M/16 is 1.37). Random routing makes n independent M/M/1 queues; a perfectly load-aware balancer approximates a single pooled M/M/n queue, several times faster at the same hardware and utilization. Below rho = 0.5 the policies look alike, which is why demos hide the difference
(L-4.3; verify with `sdm sim queue --servers C`).
</details>

### A5. Detection arithmetic

With `inter` I = 2 s, `fall` F = 3, `rise` R = 2: the range and mean of failure-to-ejection time, the range of recovery time, and failures at 1,000 rps over 4 backends with no retries.

<details><summary>Answer</summary>

The failure lands uniformly within a probe interval, so DOWN comes after u + (F-1) x I for u uniform in (0, I]: range (4 s, 6 s], mean (F - 0.5) x I = **5 s**. Recovery: (R-1) x I to R x I = (2, 4] s, mean 3 s. Failures = share x time = 250 x [4, 6] = **1,000-1,500** (mean 1,250). With retry-on-connect-failure or passive ejection the window collapses to about
one request's latency because the first failure ejects the backend for the rest (L-6.2).
</details>

### A6. Active versus passive

Why do production systems use both, and what does each miss alone?

<details><summary>Answer</summary>

Active probes find failures on idle backends and detect **recovery** (a backend that receives no traffic cannot be observed passively), but are slow (F x I) and only exercise what the probe path exercises. Passive observation sees **real errors at traffic speed** (one or a few failed requests) but cannot see that an ejected backend has recovered, and is blind to failures that
real traffic does not hit. So passive provides fast ejection, active provides re-admission and idle detection. Passive needs a guard such as Envoy's `max_ejection_percent` (default 10%) so correlated errors do not eject the whole pool.
</details>

### A7. Deep health checks

What is the failure when `/health` checks the database, and what are liveness, readiness and dependency health used for?

<details><summary>Answer</summary>

A slow or failing shared dependency makes **every** backend fail its probe at once, so the balancer ejects the whole fleet and a degraded dependency becomes a total outage that also outlasts the dependency (re-admission lag, cold fleet). Liveness (process is alive) drives restarts; readiness (this instance can serve now, local conditions only) drives the balancer;
dependency health is reported as a metric or degraded flag and is not an ejection signal. Add a panic threshold: when fewer than about half the backends are eligible, route to all (L-6.3).
</details>

### A8. Panic mode

Explain the principle behind panic mode and a case where it is wrong.

<details><summary>Answer</summary>

The principle: the balancer must never let ejections reduce capacity below demand; serving 30% errors beats serving 100% errors, and sending 100% of traffic to a small healthy remnant would overload it (the remnant fails, the cascade completes). Envoy's `healthy_panic_threshold` (default 50%) routes to all hosts when under that fraction are healthy. It is wrong when the "unhealthy" backends truly
cannot serve and the remnant has spare capacity (it adds guaranteed errors for no gain), or when sending traffic would make a recovering dependency worse; choose the threshold from capacity math (the healthy fraction below which the remnant would exceed rho = 1), not a default.
</details>

### A9. Slow start

Why does a freshly started backend need slow start, and why does least connections make the problem worse?

<details><summary>Answer</summary>

A new backend is cold: empty caches and connection pools, unwarmed JIT, lazily loaded data, so its latency at full load is bad and it may fall over (flapping). With least connections, a new backend has zero in-flight requests, so it looks the least loaded and attracts a disproportionate share immediately. Slow start ramps effective weight from near 0 to 100%
over a window (linear: w x t / S), for example HAProxy `slowstart 30s` (L-6.4).
</details>

### A10. The drain protocol

List the steps of a zero-error removal of a backend and the Kubernetes race that breaks it.

<details><summary>Answer</summary>

(1) Stop new requests (drain state, weight 0, deregistration), (2) wait for in-flight to reach 0 or a deadline, (3) handle keep-alive connections (`Connection: close` or GOAWAY so clients do not reuse a closing connection), (4) terminate. Order matters: stop new traffic first, then wait. The Kubernetes race: pod deletion removes the endpoint (propagated to balancers) and sends SIGTERM **concurrently**; a process
that exits at once keeps receiving traffic for the propagation delay (a few seconds), causing resets on every deploy; at 200 rps per pod and 5 s that is about 1,000 failures per pod. Mitigate with a `preStop` sleep longer than propagation, then graceful shutdown that serves until idle (L-6.5).
</details>

### A11. Retry amplification

State the amplification formula, why it can persist after the trigger ends, and four mitigations.

<details><summary>Answer</summary>

With a attempts per layer over d layers, the bottom service sees up to a^d x the load (3 attempts, 3 layers: 27x). Because the extra load is caused by failures and itself causes failures when the service is near capacity, the system can stay in a retry-saturated state after the original blip is gone: a **metastable failure**. Mitigations: retry at one layer only; **retry budgets** (retries
at most R of recent requests, amplification at most 1 + R per layer); exponential backoff with full jitter; retry only safe cases (connection failures before sending, 503 with Retry-After, idempotent methods); deadline propagation so no attempt starts that cannot finish; and shed at the dependency (L-14.1).
</details>

### A12. Safe retries

Which requests may a balancer retry automatically, and which not?

<details><summary>Answer</summary>

Safe: failures where the request provably never reached application logic (connect failure, refused, TLS failure before request bytes), and requests that are idempotent (GET, HEAD, OPTIONS; PUT and DELETE by definition, though application bugs may differ), always to a **different** backend and within the remaining deadline. A 503 from an overloaded backend is retryable only
under a budget. **Unsafe:** POST and other non-idempotent requests after any bytes were sent or after a timeout (the first attempt may have succeeded), unless an idempotency key makes the operation deduplicable; and anything that would exceed the budget. "Retry on 500" at the balancer is how a bad deploy returns twice the load to the broken version (L-14.1).
</details>

### A13. Timeouts

How should timeouts nest, and what is the keep-alive idle timeout rule?

<details><summary>Answer</summary>

Timeouts must nest: client > gateway > service > dependency, each leaving room for the callee's retries; otherwise a caller gives up while the callee keeps working (orphaned work that is invisible to the caller but consumes capacity). Each hop needs a short connect timeout (tens to hundreds of ms in a datacenter) and a total/read timeout derived from the SLO, never the library default
(often infinite). The idle-timeout rule: the server's keep-alive idle timeout must **exceed** the balancer's upstream idle timeout; otherwise the server closes a connection the balancer still believes is alive and the next request fails with a reset or 502 (the classic ALB with Node.js 5 s default) (L-14.2).
</details>

### A14. Token bucket

State the invariant, compute Retry-After, and compare with fixed and sliding window counters.

<details><summary>Answer</summary>

Invariant: in any interval T the bucket admits at most B + r x T cost. Retry-After = (cost - tokens) / r (e.g. 0.6 tokens short at 20/s = 30 ms), computable exactly, O(1) memory per key, lazy refill (no timer). **Fixed window** is O(1) but allows 2x the limit across a boundary (600 at 12:00:59 and 600 at 12:01:00). **Sliding window counter** estimates
prev x (1 - f) + cur in O(1), smoothing the boundary at the cost of approximation (it assumes the previous window was uniform). Sliding log is exact but O(limit) memory per key: 2M clients x 600 x 8 B = 9.6 GB versus 32 MB for counters (L-10.1).
</details>

### A15. 429 versus 503

When do you return each, and what does `Retry-After` need?

<details><summary>Answer</summary>

**429** when this client exceeds its policy (rate limit): tells the client "you". **503** when the system sheds load or has no capacity: "everyone", state-based, regardless of identity. Do not use 403 or 500. `Retry-After` (seconds or HTTP-date) should be computed, not guessed, and clients must add jitter, because many clients told "1 s" will all retry at T+1 s and re-create the spike. Add observable counters of
allowed and limited per key class and roll out new limits in shadow mode first (L-10.4).
</details>

### A16. Distributed limiting

Compare local limits with a shared Redis limiter, and state the correct fail policy discussion.

<details><summary>Answer</summary>

Local per-instance limit L/k: no shared state, no extra hop, but wrong under uneven traffic (a client concentrated on 2 of 8 instances is rejected at 37.5% of its legitimate rate in the Drill 12 example) and under changes of k; with k independent instances and no splitting, the effective limit becomes k x L (Lab 6 Break it). A shared counter in Redis is exact but adds a round trip (about 0.2-1 ms) and a dependency; read-modify-write must be one
atomic Lua script (GET then INCR, or INCR then EXPIRE, are racy). Fail policy is a product decision: fail open (admit, protect availability, risk overload and abuse, usually with a local fallback at about 2x the per-instance share) or fail closed (protect the backend, cause an outage) (L-10.2).
</details>

### A17. Shedding versus rate limiting

Differences, and four rules for good shedding.

<details><summary>Answer</summary>

Rate limits enforce **policy per client regardless of system health**; shedding reacts to **system state regardless of client identity**. Production needs both. Shedding rules: (1) shed **early** and cheaply, before parsing, auth or queueing, so rejection costs far less than service; (2) **bound every queue** by length and age, drop requests whose deadline has passed;
(3) **prioritize**: shed batch and prefetch before checkout and health endpoints; (4) under overload prefer **LIFO** (or adaptive LIFO with CoDel-style delay control) so served requests are the ones most likely still wanted. Beyond rho = 1 with an unbounded queue, goodput under the deadline collapses to zero (congestion collapse) (L-11).
</details>

### A18. Concurrency limits

Why is a concurrency limit often better than a rate limit for protecting a service, and how do you derive it?

<details><summary>Answer</summary>

By Little's law in-flight L = lambda x W. A limit of L_max = capacity x acceptable latency (800 rps x 50 ms = 40) automatically reduces the admitted rate as latency grows (200 ms gives at most 40/0.2 = 200 rps), whereas a rate limit keeps admitting 800 rps into a slow system and in-flight work grows 4x. The limit can be static (from load tests) or adaptive (AIMD, a latency gradient: Netflix concurrency-limits).
Weakness: it sheds when slowness comes from a dependency that shedding will not fix; combine with timeouts and circuit breaking (L-11).
</details>

### A19. Autoscaling

Give the HPA formula, the delay budget, three scaling signals and their problems, and the thrash remedies.

<details><summary>Answer</summary>

desired = ceil(current x currentMetric / targetMetric), evaluated about every 15 s with a 10% tolerance and a scale-down stabilization of 300 s (Kubernetes defaults). Delay budget: metric aggregation (15-60 s) + decision (15-60 s) + provisioning (5-30 s container, 60-180 s VM) + warm-up (30 s+): **1-5 minutes**, so you need headroom (target 50-60% utilization), shedding to survive the gap, and
predictive scaling for known ramps. Signals: CPU (useless for I/O-bound services, lagging), in-flight per replica (near ideal), latency (lagging and rises with a slow dependency where more replicas do not help), queue depth (good for workers). Thrash remedies: asymmetric cooldowns (out fast, in slow), hysteresis gap (out above 70%, in below 40%), step limits, and not scaling in on a metric your own scale-out changed (L-12).
</details>

### A20. Canary statistics

How many canary requests detect 0.1% -> 0.2% errors, how long at 10 rps, and why compare against a simultaneous baseline?

<details><summary>Answer</summary>

n = (1.96 + 0.84)^2 x (p1 q1 + p2 q2) / (p2 - p1)^2 = 7.84 x 0.002995 / 0.000001 = **about 23,500** canary requests (two-sided 5%, power 80%). At 10 rps (1% of 1,000 rps) that is about **39 minutes**; at 50 rps (5%) about 8 minutes. Weights are probabilities, so short windows are noisy (the first 100 requests at 1% may hold 0 or 3 canary requests). Compare against a **simultaneous**
baseline (same time, same traffic mix) because traffic and error rates vary by time of day and day of week; yesterday's numbers do not control for that. For stable per-user experience, hash a user key into 0-99 and send users below the percentage to the canary, at the cost of correlated observations (less statistical power per request) (L-13).
</details>

### A21. Hashing and bounded load

When do you use consistent hashing, what are its failure modes, and what does bounded load fix?

<details><summary>Answer</summary>

When locality is the goal: cache affinity, shard ownership, sticky workers. Pool change moves only about 1/n of keys (versus (n-1)/n for mod n: 90.9% for 10 to 11 backends). Failure modes: load imbalance with few virtual nodes (use 100-200 per server), **hot keys** (one key can overload its owner regardless of the ring), and cascading overload when a failed node's keys spill to its single
neighbor. Bounded-load consistent hashing caps each backend at c x average load (e.g. 1.25x) and spills excess to the next on the ring, trading a bit of key movement for a hard bound. For stateless services prefer p2c (L-4.1, L-4.4).
</details>

### A22. Balancer high availability and multi-region

How do you remove the load balancer as a single point of failure, and what limits DNS-based regional failover?

<details><summary>Answer</summary>

Options: active-passive pair sharing a floating IP (VRRP, e.g. keepalived), with seconds of failover and idle standby capacity; active-active behind ECMP or anycast (many identical balancers announce the same IP; flows are spread by hash, with connection tracking or consistent hashing to survive membership changes); DNS multiple A records or a managed
global balancer in front of regional ones. Two layers is common: an L4 tier (Maglev-style or ECMP) in front of an L7 fleet. DNS failover is limited by TTLs and by clients and resolvers that cache beyond them: time to shift traffic is minutes, not seconds, so keep TTLs low, health-check endpoints per region, and size each region for the failover load
(N+1 at the region level) (L-8, L-16).
</details>

---

## Part B: Interview-style prompts

Time-box each to 35-45 minutes, speak out loud, draw. After each, score yourself with the rubric below. A strong answer includes the "listen for" items.

### Prompt 1: Design the edge balancing for an API

"An API receives 20,000 rps at peak (3x average), runs on 12 stateless backends of 2,500 rps each, and has 1,500 partner clients with contracted limits. Design the load-balancing and traffic-management layer."

Listen for: peak versus average capacity and N+1 arithmetic (20,000 / (11 x 2,500) = 0.73 after one loss; with 12 backends normal 0.67); L7 fronted by L4 or DNS for HA of the balancer itself; p2c or leastconn as default and why (variable cost, in-flight signal), chash only if locality is needed;
active plus passive health checks with numbers (detection time, false positives), slow start, panic threshold; graceful drain and deploy procedure; per-partner token buckets (key choice, burst, 429 plus exact Retry-After, shadow rollout, where state lives); load shedding with a bound on queues and priorities; retries limited to idempotent
requests with a budget; timeouts that nest; metrics and the alerts they drive; a test plan with failure injection (kill, hang, slow, overload).

### Prompt 2: Diagnose an incident

"Last night a 20-second database blip turned into a 40-minute outage for the whole service. Retries were enabled at the mobile client, the gateway and the service (3 attempts each). Autoscaling added pods during the incident but errors continued. Explain what happened and what you change."

Listen for: amplification 3^3 = 27x on the database; metastable failure (self-sustaining, the trigger is gone but the state persists); why autoscaling does not help (the bottleneck is the database, new pods add more retry load; cold pods); how to confirm with metrics (request rate to the database versus client request rate, retry counters, 5xx by layer); the fix list:
one retry layer, budgets (1 + R), jittered backoff, deadlines, shedding at the dependency, circuit breaking, concurrency limits, graceful degradation; recovery tactic during the incident (shed or cut traffic to break the loop, then restore gradually with slow start); post-incident tests (a retry storm game day, Lab 7).

### Prompt 3: A multi-tenant rate limiter

"Design per-tenant rate limiting for a gateway fleet of 20 instances across 2 regions, 100,000 tenants, limits from 10 to 5,000 rps, bursts allowed, and weighted cost per endpoint. Handle limiter failure and explain the client contract."

Listen for: algorithm choice (token bucket with weighted cost; sliding counter for per-minute quotas) and memory arithmetic; local versus shared state trade (uneven traffic and k x limit problems, Redis with an atomic Lua script, sharding by tenant key, RTT cost of 0.2-1 ms and about 100k ops/s per node as an order of magnitude); a hybrid (local token leases refilled from a shared store, accepting
bounded inaccuracy) for the hot path; cross-region: per-region budgets or asynchronous reconciliation, with the explicit accuracy loss; fail-open versus fail-closed with a local fallback at about 2x share; keys and tiers (IP weak, API key, tenant, endpoint); 429 with exact Retry-After and jitter advice, headers semantics, observability and shadow mode; fairness (max-min), sum of guaranteed quotas versus real capacity (overbooking policy).

### Prompt 4: The uneven fleet

"A gRPC service has 10 replicas behind a cluster-IP service. One replica is at 90% CPU, the others at 10%. A deploy makes it worse. Then an engineer proposes autoscaling on CPU and moving to least-connections. What do you say?"

Listen for: the HTTP/2 connection-level balancing trap (kube-proxy balances connections, a long-lived multiplexed connection pins), why deploys worsen it (clients reconnect to the first available replicas; new replicas are empty), fixes (L7 balancing such as Envoy, client-side balancing over a headless service with p2c, `MAX_CONNECTION_AGE` plus GOAWAY and jittered
reconnects), why CPU-based autoscaling on the average is misleading when load is skewed (the average of 90 and nine 10s is 18%; scale-out would not trigger or would add idle pods), per-replica in-flight as the signal, and why least-connections is incomplete without per-request balancing and breaks down with many independent clients (herding) while p2c is robust; how to verify (per-replica request rate metrics, connection counts).

### Scoring rubric

Score each criterion 0-4: 0 absent, 1 mentioned incorrectly, 2 correct but generic, 3 correct with numbers and trade-offs, 4 correct with numbers, trade-offs, a failure scenario and how you would test it.

| Criterion | Weight | What 3-4 looks like |
|---|---|---|
| Quantitative reasoning | 25% | derives capacity, N+1, detection window, amplification, sample size with correct arithmetic and units |
| Mechanism accuracy | 20% | correct about algorithms, health state machine, drain, token bucket, retry rules; no invented facts; flags uncertainty |
| Failure thinking | 20% | enumerates slow, dead, overloaded and flapping cases; blast radius; metastable and cascading behavior; N-1 capacity |
| Trade-offs and decisions | 15% | compares at least two options per decision with criteria, picks one, and says what would change the decision |
| Operability and verification | 10% | metrics and alerts, rollout and rollback, a concrete failure-injection test plan (as in the project suite) |
| Communication | 10% | structure (requirements, estimation, design, failure, rollout), diagram, concise, checks assumptions out loud |

Total = sum of (score / 4 x weight). Bands: **85-100** staff-level; **70-84** senior (strong, one dimension generic); **50-69** mid-level (right components, thin numbers or failure analysis); **below 50** revisit the lesson sections named in the questions you missed, then redo the labs for them.
