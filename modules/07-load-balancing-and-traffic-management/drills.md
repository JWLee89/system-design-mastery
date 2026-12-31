# Module 07 drills: Load balancing and traffic management

Twenty drills: estimation (1-14), reasoning about tail latency (15), failure walkthroughs (16-17), diagram-from-memory (18), and capacity
and migration arithmetic (19-20). Do each on paper first, with units, then open the answer. Every calculation below was recomputed; where a drill
can be checked with `sdm` the command is given. Assumptions are stated in the drill; if you change an assumption, redo the arithmetic.

Conventions: rho is utilization, lambda is arrival rate (requests per second), n is the number of backends, I is the health-probe interval,
`fall`/`rise` are consecutive-probe thresholds (F, R).

---

## Drill 1: N+1 at peak, not at average

(a) Four identical backends run at rho = 0.8. One dies. What is the survivors' utilization?
(b) Six backends run at rho = 0.75. One dies. Utilization after?
(c) Peak load is 9,000 rps and each backend can do 2,000 rps. Find the smallest n such that after losing one backend the survivors are at or below
rho = 0.85. What is the pre-failure utilization at that n?

<details><summary>Answer</summary>

After a loss, load per survivor scales by n/(n-1).
(a) 0.8 x 4/3 = **1.067**: overloaded (queues grow without bound, requests fail). (b) 0.75 x 6/5 = **0.90**: survivable but queueing is
severe (mean sojourn 10x service time for M/M/1-like behavior).
(c) After loss: 9,000 / ((n-1) x 2,000) <= 0.85 gives n-1 >= 9,000 / 1,700 = 5.29, so n-1 = 6 and **n = 7**. Pre-failure utilization 9,000 / (7 x 2,000)
= **0.643**; post-failure 9,000/12,000 = 0.75 (n = 6 would give 0.9 post-failure, over the 0.85 target, as in (b)).
Lesson: size for N+1 **at peak** and then also account for the detection delay during which the dead backend still receives traffic (L-1, L-6.2).
</details>

---

## Drill 2: The detection arithmetic

lambda = 3,000 rps over n = 6 backends, round robin, probe interval I = 1 s, fall F = 3, no retries, no passive checks. One backend crashes and refuses
connections. (a) Range and mean of failed requests until ejection. (b) The failures as a fraction of that minute's traffic. (c) Re-tune to I = 250 ms, F = 2:
new range. (d) Four balancer instances each probe all six backends every second. How many probes per second does the fleet send, and per backend?

<details><summary>Answer</summary>

Per-backend share = 3,000 / 6 = 500 rps. Time from failure to DOWN lies in ((F-1) x I, F x I] = (2 s, 3 s] with mean (F - 0.5) x I = 2.5 s.
(a) failures = 500 x (2 to 3 s) = **1,000 to 1,500**, mean **1,250**.
(b) A minute carries 180,000 requests: **0.56% to 0.83%**.
(c) (F-1) x I = 0.25 s to F x I = 0.5 s: 500 x [0.25, 0.5] = **125 to 250** failures. Cost: a 0.5 s pause (GC) now ejects a healthy backend (Lab 3 Part B).
(d) 4 x 6 / 1 s = **24 probes/s** total, 4 probes/s per backend, which is negligible at this scale; at 20 instances x 200 backends it would be 4,000/s, a real load.
</details>

---

## Drill 3: Round robin versus a slow backend

Five backends. Four have capacity 250 rps; one has capacity 50 rps. (a) Maximum offered load that round robin can serve without failures. (b) The sum of capacities.
(c) At lambda = 500 rps, what fraction of requests fail under round robin (backends reject when saturated), and what is each fast backend's utilization?
(d) What does a perfect load-aware algorithm achieve at 500 rps?

<details><summary>Answer</summary>

(a) Round robin gives each backend lambda/5, so the limit is 5 x min(capacity) = 5 x 50 = **250 rps**. (b) 4 x 250 + 50 = **1,050 rps** (4.2x more).
(c) Per-backend share 100 rps; the slow backend can serve 50 and rejects 50, so failures = 50 / 500 = **10%**; fast backends run at 100/250 = **40%**.
(d) The load-aware share is proportional to capacity: slow gets 50/1,050 = 4.76% = 23.8 rps, fast backends 119 rps each (47.6% utilization). Zero failures; usable capacity
approaches 1,050 (L-4.3).
</details>

---

## Drill 4: What least connections converges to

Three backends with service times 10 ms, 10 ms and 40 ms, each with 8 concurrent slots. (a) Per-backend capacity and the sum. (b) The maximum load round robin can carry. (c) Under least
connections at saturation, what share does each backend receive? (d) Why does the share not depend on the offered load?

<details><summary>Answer</summary>

(a) Capacity = slots / service time: 8/0.010 = 800, 800 and 8/0.040 = 200 rps; sum **1,800 rps**. (b) Round robin: 3 x 200 = **600 rps** (3x less).
(c) Least connections equalizes in-flight counts c; rate_i = c / S_i, so shares are proportional to 1/S_i = 100 : 100 : 25 = 4 : 4 : 1, i.e. **44.4%, 44.4%, 11.1%**.
(d) Because equal in-flight counts imply rates inversely proportional to service times regardless of total rate; as long as the slow backend's share (11.1% of lambda) is below its capacity
(200 rps), i.e. lambda <= 1,800, everything is served. Check against the lab: service times 20, 20, 20, 100 ms give shares 5:5:5:1 = 31.25%, 31.25%, 31.25%, 6.25% and a ceiling of 80/0.0625 = 1,280 rps.
</details>

---

## Drill 5: Replica sizing from first principles

A service receives a peak of 6,000 rps. Mean service time is 25 ms and each replica runs 16 worker threads. Target utilization at peak is 0.6. (a) Replicas needed. (b) Utilization at
peak with that many replicas, and after losing one. (c) What changes if the target were 0.8?

<details><summary>Answer</summary>

Offered work = lambda x S = 6,000 x 0.025 = **150 busy-worker-equivalents**. (a) replicas = ceil(150 / (16 x 0.6)) = ceil(15.625) = **16**.
(b) Peak utilization = 150 / (16 x 16) = **0.586**; after losing one: 150 / (15 x 16) = **0.625** (slightly above the 0.6 target but far from saturation; rounding 15.6 up to 16 is what buys the N+1 slack).
(c) ceil(150 / (16 x 0.8)) = ceil(11.72) = **12** replicas; one loss gives 150/(11 x 16) = **0.852**: tolerable only if the latency budget at 0.85 utilization allows it. Autoscaling lag (L-12) is the argument for 0.5-0.6.
</details>

---

## Drill 6: Canary sample size and duration

Baseline error rate 0.5%. You want to detect a regression to 1.0% at 5% significance (two-sided) and 80% power. (a) Canary requests required (use n = (1.96 + 0.84)^2 x (p1 q1 + p2 q2) / (p2 - p1)^2).
(b) Duration with a 2% canary at 2,000 rps total. (c) Required requests and duration for 0.1% -> 0.2% at 40 canary rps. (d) What happens to (a) if the effect to detect halves to 0.5% -> 0.75%?

<details><summary>Answer</summary>

(a) (2.8)^2 = 7.84. p1 q1 = 0.005 x 0.995 = 0.004975; p2 q2 = 0.01 x 0.99 = 0.0099; sum 0.014875; (p2 - p1)^2 = 0.000025. n = 7.84 x 0.014875 / 0.000025 = **4,665** canary requests.
(b) Canary rate = 2% x 2,000 = 40 rps; 4,665 / 40 = **117 s** (about 2 minutes).
(c) p1 q1 + p2 q2 = 0.000999 + 0.001996 = 0.002995; difference squared 0.000001; n = 7.84 x 2,995 = **23,481**; at 40 rps that is **587 s** (9.8 minutes).
(d) p2 = 0.0075: p2 q2 = 0.0075 x 0.9925 = 0.007444; sum = 0.004975 + 0.007444 = 0.012419; (p2 - p1)^2 = 0.0025^2 = 0.00000625; n = 7.84 x 0.012419 / 0.00000625 = **15,578**. Halving the effect (0.5 to 0.25 percentage points) multiplied n by 3.3, close to the
4x of the 1/effect^2 rule (the variance term shrinks slightly). Small effects on low base rates need tens of thousands of canary requests.
</details>

---

## Drill 7: Retry amplification

A request passes through three layers (client, gateway, service) before reaching a database. Each layer makes up to 3 attempts. The database's normal load is 300 rps and its capacity is 1,000 rps. (a) Worst-case
load on the database when it is failing everything. (b) Same if only the layer adjacent to the database retries (3 attempts), others 1. (c) With a retry budget of 10% at every layer. (d) With a 10% budget at only the layer adjacent to the database.

<details><summary>Answer</summary>

(a) 3^3 = 27x: 27 x 300 = **8,100 rps** (8.1x capacity: the failure is self-sustaining). (b) 3x: **900 rps**, below capacity 1,000, so the system is saturated but not wildly over, and recovers when the fault clears.
(c) Each layer's retries are at most 10% of the requests it receives, so amplification per layer is 1.1 and it compounds: 1.1^3 = 1.331: **399 rps**. (d) 1.1 x 300 = **330 rps**.
Plus the floor of free retries in implementations that have one. Lessons: retry at one layer, use budgets, and note that compounding budgets at every layer still sum to 1.33x (L-14.1).
</details>

---

## Drill 8: Fan-out tail

A page calls N backends in parallel and waits for all. Each backend is "slow" (beyond its own p99) independently with probability 1%. (a) Probability the page is slow for N = 50 and N = 200. (b) For N = 50,
what per-backend slow probability keeps the page slow rate at or below 5%?

<details><summary>Answer</summary>

(a) P(slow) = 1 - 0.99^N: N = 50: **39.5%**; N = 200: **86.6%** (N = 100 is 63.4%, the lesson's number). (b) 1 - (1 - p)^50 <= 0.05 gives (1 - p) >= 0.95^(1/50) = 0.998975, so **p <= 0.1025%**, i.e. each backend must be slow less than about 1 in 975
requests: the per-backend p99.9 becomes the page's p95. This is why hedging and tail tolerance matter more as fan-out grows (L-14.3).
</details>

---

## Drill 9: Token bucket arithmetic

Bucket capacity B = 50 tokens, refill r = 20 tokens/s, request cost 1 (search requests cost 5). (a) Maximum admitted in any 10 s window. (b) A client sending 100 rps constantly: steady-state admitted fraction. (c) Bucket holds 0.4 tokens; what Retry-After does a cost-1 rejection report? (d) A cost-5 request arrives with 2 tokens: Retry-After?

<details><summary>Answer</summary>

(a) At most B + r x T = 50 + 20 x 10 = **250**. (b) Admitted rate converges to r = 20 rps: **20%** (after the initial burst of 50 is spent in the first 50/(100-20) = 0.625 s). (c) Needs 0.6 more tokens: 0.6 / 20 = **0.03 s = 30 ms** (the integer `Retry-After` header must round up to 1 s, which is why a millisecond header is
better). (d) Needs 3 more tokens: 3 / 20 = **0.15 s**. Always compute, never guess (L-10.1).
</details>

---

## Drill 10: Window boundaries

Limit: 600 requests per minute. (a) Maximum admitted in any 2-second interval with a fixed window. (b) A sliding-window counter has prev = 600, cur = 100 and the current window is 25% elapsed. What is its estimate and how many more requests are admitted
immediately? (c) At what elapsed fraction f would a client that stopped after cur = 100 see its estimate fall to 100?

<details><summary>Answer</summary>

(a) 600 at the end of one window plus 600 at the start of the next: **1,200 in 2 s**, 2x the intended rate (and the same 1,200 can arrive inside any single second that straddles the boundary). (b) Estimate = prev x (1 - f) + cur = 600 x 0.75 + 100 = **550**; **50** more are admitted immediately (to reach 600), and then the estimate
climbs further as cur grows. (c) 600 x (1 - f) + 100 = 100 means f = 1: only at the end of the window does the previous window's influence vanish (and then cur becomes prev, which is 100 at weight 1).
The weighting is why the sliding counter is smooth but approximate (L-10.1).
</details>

---

## Drill 11: Memory of limiter designs

2 million active clients, limit 600 requests per minute each. (a) Worst-case payload of a sliding-window log with 8-byte timestamps. (b) Payload of a token bucket (8-byte token count + 8-byte timestamp) or a sliding-window counter (two 8-byte counts) per client.
(c) The ratio. (d) What is overhead outside the payload that you would still have to budget?

<details><summary>Answer</summary>

(a) 2,000,000 x 600 x 8 B = **9.6 GB** (1.2 x 10^9 timestamps). (b) 2,000,000 x 16 B = **32 MB**. (c) 9.6 GB / 32 MB = **300x**. (d) Key storage (client id strings, 16-64 B), hash table slack (load factor, typically 1.3-2x), allocator overhead, locks or shards. Realistic budget for the counters: 150-400 MB
at 2M keys (about 75-200 bytes per key all-in; measure yours in Lab 6 Task 5). The log is justified only for small, high-value limits (login attempts).
</details>

---

## Drill 12: Per-instance limits versus a global limit

A global limit of 1,000 rps per client is enforced as 125 rps in each of 8 gateway instances, with no sharing. A client sends 400 rps and (because of connection stickiness) 200 rps lands on each of two instances. (a) What is admitted and what is wrongly rejected? (b) If the client instead
spread evenly over all 8 instances at 1,200 rps, what is admitted versus the global intent? (c) What is the failure mode of the shared Redis alternative?

<details><summary>Answer</summary>

(a) Each of the two instances admits 125 of 200: 250 admitted of 400, **150 rejected = 37.5%**, even though the client is at 40% of its global limit (all 400 should pass). (b) 150 rps per instance exceeds 125, so admitted 8 x 125 = 1,000 of 1,200 (matching the intent in the uniform case; the per-instance split is accurate only when
traffic is uniform). (c) A shared Redis adds a round trip (about 0.2-1 ms) and a dependency: if Redis is slow or down, choose fail-open (admit, risk overload; commonly with a local fallback limiter at about 2x the per-instance share) or fail-closed (reject, causing an outage). It must be an atomic read-modify-write (Lua script) to avoid
the INCR/EXPIRE race (L-10.2).
</details>

---

## Drill 13: Little's law as a concurrency limit

A service handles 800 rps at a latency of 50 ms. (a) How many requests are in flight on average? (b) You set a concurrency limit equal to that number, across 4 replicas. What per-replica limit? (c) A dependency slows down and latency becomes 200 ms with the same limit: what throughput does the limit allow, and what fraction of 800 rps
offered is shed? (d) What is the benefit versus a rate limit of 800 rps?

<details><summary>Answer</summary>

(a) L = lambda x W = 800 x 0.05 = **40**. (b) **10 per replica**. (c) Throughput <= L / W = 40 / 0.2 = **200 rps**; the other 600 of 800 offered are shed: **75%**. (d) A rate limit admits 800 rps regardless of how slow the system has become, so in-flight work grows (800 x 0.2 = 160 in flight, 4x the design point, with
memory and queueing blowing up); a concurrency limit self-adjusts to the slowness (L-11). The cost: it sheds even though the cause (the dependency) may not be fixed by shedding; combine with timeouts and circuit breaking.
</details>

---

## Drill 14: Autoscaler arithmetic and the delay budget

(a) HPA on CPU with target 60%, 10 replicas at 90% CPU: desired replicas? (b) Same but at 63%? (c) Add up the reaction time: metric aggregation 30 s, decision interval 15 s, provisioning 90 s, warm-up 30 s. (d) Traffic doubles within 30 s while the fleet ran at rho = 0.6. How overloaded is the existing fleet and for how long, and
what minimum fraction of requests must be shed to keep the rest healthy?

<details><summary>Answer</summary>

(a) ceil(10 x 90/60) = ceil(15) = **15**. (b) Ratio 63/60 = 1.05, inside the default 10% tolerance: **no change** (10). (c) 30 + 15 + 90 + 30 = **165 s** (2 min 45 s). (d) Demand becomes 2 x 0.6 = 1.2 of current capacity: **rho = 1.2**. New capacity arrives only after about 165 s, and traffic reached the peak after 30 s, so about **135 s** of overload. Demand exceeds capacity
by 20%, so to hold the fleet at rho <= 1 you must shed at least 1 - 1/1.2 = **16.7%** (and more to keep latency sane: at rho = 0.9 the shed fraction is 25%). Headroom (target 0.5-0.6), shedding, and predictive scaling are the three answers (L-12).
</details>

---

## Drill 15: Why one slow backend still hurts p99 under least connections

Eight backends; seven answer in about 20 ms, one answers in about 100 ms (5x slower). Assume the slow backend's entire latency distribution lies above the fast ones'. (a) Under round robin, the slow backend's request share, and which of its quantiles is the fleet's p99. (b) Under least connections or p2c (in-flight counts equalize, so shares are proportional to 1/service time), the slow
share, and which of its quantiles is the fleet's p99. (c) What finally removes the effect?

<details><summary>Answer</summary>

(a) Share 1/8 = **12.5%**. The fleet's p99 is the point above which 1% of all requests lie; the fast backends supply 87.5% of the mass, so the p99 sits at the slow backend's quantile (0.99 - 0.875)/0.125 = **0.92**: the fleet p99 is the slow node's p92, roughly 5x the healthy p99.
(b) Weights 7 x 1 and 1 x 0.2: slow share = 0.2 / 7.2 = **2.78%**; fast mass 97.22%; fleet p99 = slow backend's quantile (0.99 - 0.9722)/0.0278 = **0.64**, i.e. its median-ish (about p64). Better, but still 100 ms-scale: with a 2.8% share (above 1%) the p99 does not recover.
(c) Outlier ejection or routing weight toward zero for the slow node (peak EWMA with a strong latency penalty, passive ejection on latency, or replacing the node) brings its share under 1%, at which point the fleet p99 returns to the fast distribution. The probabilistic lesson: **any backend whose share exceeds the tail fraction you
care about controls that tail**.
</details>

---

## Drill 16: Failure walkthrough: the deep health check

A balancer fronts 12 backends. `/health` runs `SELECT 1` against the shared database with a 1 s timeout; probes run every 2 s, `fall` 3. The database starts answering in 3 s (overloaded by a batch job). Describe, with numbers, what the balancer does, what users see, what the fleet is doing, and what the correct design is.

<details><summary>Answer</summary>

Timeline: every probe now times out at 1 s, so all 12 backends fail every probe at the same instant. After 3 consecutive failures (about 4-6 s; (F-1) x I to F x I) the balancer marks **all 12 DOWN**. Users get 503 from the balancer ("no server available") **100% of the time**, even though
the application can still serve cached pages, static content and anything not needing that database. Worse, the outage outlasts the database problem: probes need `rise` successes (2 x 2 s = at least 2-4 s) after the database recovers, the recovered fleet is cold (no slow start) and receives the full backlog of client retries at once.
Why it is the wrong shape: the health signal encodes a *shared* dependency, which fails all members simultaneously, and ejection removes capacity that the dependency failure did not remove. Fixes: (1) separate **liveness** (process up), **readiness** (this instance can serve; local conditions only: not shutting down, pool initialized), and **dependency health** (emitted as a metric,
degraded-mode flag in responses; never an ejection signal); (2) a panic threshold: when fewer than 50% of backends are eligible, route to all (with 0 of 12 eligible it routes to all 12, and the cached 40-60% of requests succeed); (3) slow start on re-admission; (4) shed or degrade at the application (serve stale) rather than at the balancer.
</details>

---

## Drill 17: Failure walkthrough: the deploy that fails for seconds

A 10-pod service takes 2,000 rps. During a rolling deploy each pod is replaced in turn (about 20 s per pod). The pod exits immediately on SIGTERM; endpoint removal reaches the balancer in 5 s. (a) Failures per pod replaced and per deploy. (b) As a percentage of deploy traffic. (c) With a `preStop` sleep of 10 s and graceful shutdown finishing in-flight requests in under 1 s.
(d) What if propagation sometimes takes 12 s?

<details><summary>Answer</summary>

Per-pod share = 2,000 / 10 = 200 rps. (a) Between SIGTERM and endpoint removal the balancer still routes there: 200 x 5 s = **1,000 failures per pod** (connection refused/reset), **10,000 per deploy**. (b) The deploy lasts 10 x 20 s = 200 s and carries 400,000 requests: 10,000 / 400,000 = **2.5%** (consistent with "errors on every deploy": a visible blip for every user whose request lands on the terminating pod).
(c) The pod keeps serving for 10 s after the removal starts; propagation (5 s) is shorter, so by SIGTERM time no traffic arrives; in-flight requests finish in under 1 s: **0 failures**. (d) With 12 s propagation and 10 s `preStop`, traffic arrives for 2 s after the process starts shutting down: 200 x 2 = **400 failures per pod** unless graceful shutdown keeps accepting (and finishing) requests
until it is idle; the rule is `preStop` > worst-case propagation, and the process should drain until in-flight reaches 0 rather than for a fixed time. See Lab 9 for the HAProxy equivalent.
</details>

---

## Drill 18: Diagram from memory

Draw, without looking: (a) the four decisions the balancer makes for every request and the loops that feed them, (b) the backend state machine, with transition triggers. Then compare.

<details><summary>Answer</summary>

(a) Four decisions in order: **admit?** (rate limit, quota, shed), **which pool?** (host/path/weight/region), **which member?** (algorithm over the healthy set), **what if it fails?** (timeout, retry on another, hedge, break). Two slower loops feed the third decision: health/outlier detection (seconds) maintains the healthy set; autoscaling (minutes) maintains the pool.

```mermaid
flowchart LR
    C[Client] --> A{Admit?<br/>rate limit, shed}
    A -- 429 or 503 --> C
    A --> R[Route pool<br/>weights, canary]
    R --> S{Select member<br/>rr, wrr, leastconn, p2c, chash}
    S --> B[Backend]
    B -- failure --> F{Retry?<br/>idempotent, budget,<br/>different backend}
    F -- yes --> S
    F -- no --> E[502 / 504]
    H[(Healthy set<br/>active + passive)] -.-> S
    AS[Autoscaler] -.-> B
```

(b) State machine, with triggers:

```mermaid
stateDiagram-v2
    [*] --> Warming: added
    Warming --> Healthy: ramp complete (slow start)
    Healthy --> Suspect: 1 failure
    Suspect --> Healthy: success
    Suspect --> Down: fall consecutive probe failures
    Healthy --> Ejected: consecutive 5xx / resets (passive)
    Ejected --> Warming: eject time over AND probe passes
    Down --> Warming: rise consecutive probe successes
    Healthy --> Draining: operator or deploy
    Draining --> Drained: in-flight == 0 or deadline
```

Check that you placed slow start between recovery and full weight, that `draining` is reached from operator action (not health), and that passive ejection needs an active probe to re-admit.
</details>

---

## Drill 19: WebSocket drain without a reconnect storm

A gateway fleet holds 60,000 WebSocket connections on 12 pods, evenly spread. One pod must be drained for a deploy. (a) Connections on the pod and the per-survivor increase. (b) If the pod closes all connections at once and clients reconnect immediately, handshakes per second at the start; at 2 ms of CPU per TLS handshake, how much CPU time is
that? (c) If clients are told to reconnect uniformly over 60 s with jitter, handshake rate and CPU. (d) What other bound must a drain have?

<details><summary>Answer</summary>

(a) 60,000 / 12 = **5,000** connections; survivors take 5,000 / 11 = **454.5** each, an increase of 454.5 / 5,000 = **9.1%**. (b) About **5,000 handshakes within a second**; CPU = 5,000 x 2 ms = **10 core-seconds**, spread over 11 pods about 0.91 core-seconds each in that second, a visible CPU and latency spike, and every client's session
state must be re-established at the same time (plus 11 pods' accept queues and a thundering herd on any session store). (c) 5,000 / 60 s = **83.3 handshakes/s** total (about 7.6/s per survivor), CPU 0.17 core-seconds per second in total, a 60x reduction of the peak; (d) an overall drain **deadline** (for example 90 s, `terminationGracePeriod`) after which
remaining connections are closed, and a rule for clients to honor a "going away" message (close code 1001) with randomized reconnect delay (L-15).
</details>

---

## Drill 20: What a pool change costs, per scheme

Ten cache backends, keys hashed to a backend. An eleventh is added. (a) Fraction of keys that change backend with `hash(key) mod n`, with consistent hashing (enough virtual nodes), and with jump hash. (b) For 1M hot keys and a 95% hit ratio before, the hit ratio immediately after for mod versus consistent (assume moved keys miss, others hit as before). (c) Command to check (a).

<details><summary>Answer</summary>

(a) mod n: a key stays only if hash mod 10 = hash mod 11, which holds for **1/11** of keys, so **90.9%** move. Consistent hashing and jump hash move only the keys that the new node takes over: **1/11 = 9.1%** (consistent hashing with few virtual nodes is noisier: 7-12%).
(b) mod: only 9.1% of keys stay, so hit ratio is about 0.95 x 0.091 = **8.6%**; the cache is effectively cold and the database absorbs about 91% of reads. Consistent: 0.95 x 0.909 = **86.4%**, losing about 8.6 points. (This also assumes the new node starts empty, so keys it takes miss once: that is the 9.1%.)
(c) `sdm sim shard --nodes 10 --scheme mod --keys 1m --add-node --seed 5` (expect about 0.909 moved), then `--scheme consistent --vnodes 128` and `--scheme jump` (expect about 0.091). Bounded-load consistent hashing adds a small amount of additional movement in exchange for a cap on the busiest backend (L-4.1).
</details>
