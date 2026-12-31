# Module 02 drills: estimation, reasoning, diagrams, failure walkthroughs

Nineteen drills. Work each one on paper first (a calculator is fine, a simulator is not), write your answer, then open the details. Every number in the answers was recomputed; where a result is a model estimate it says so. Formulas are in the lesson (`README.md`) sections 3-13.

Format: **E** estimation, **R** reasoning, **D** diagram from memory, **F** failure walkthrough.

---

## Drill 1 (E): Little's law on three boundaries

A service handles 1,500 req/s with a mean latency of 80 ms. Each request holds one database connection for 12 ms. The connection pool has 20 connections. A client library that calls the service uses 48 connections to it and the service call takes 30 ms.

(a) How many requests are in flight inside the service? (b) How many pool connections are in use on average, and what is the pool utilization? (c) What does Erlang C say about queueing in that pool? (d) What is the maximum request rate the client can push through its 48 connections? How many connections are needed for 4,000 req/s?

<details><summary>Answer</summary>

(a) L = lambda * W = 1,500 * 0.080 = **120** requests in flight (so at least 120 threads or equivalent, if each request occupies a thread for its whole life).

(b) Pool boundary: L = 1,500 * 0.012 = **18** connections in use, utilization 18 / 20 = **90%**.

(c) Offered load a = 18 Erlangs on c = 20 servers (rho = 0.9). The Erlang B recurrence (B(0) = 1, B(k) = a B(k-1) / (k + a B(k-1))) ends at B = 0.109; C = B / (1 - rho (1 - B)) = 0.109 / (1 - 0.9 * 0.891) = **0.55**: more than half of the requests wait for a connection. Mean wait Wq = C / (c * mu - lambda) with mu = 1/0.012 = 83.33 per second: 0.5508 / (1,666.7 - 1,500) = **3.3 ms**, that is 28% of the 12 ms hold time. A pool that "looks 10% idle" adds a quarter to every connection-bound step, and the multiplier grows fast above 90%.

(d) Throughput <= concurrency / latency = 48 / 0.030 = **1,600 req/s**. For 4,000 req/s: 4,000 * 0.030 = **120** connections (the same Little's law result as in (a), seen from the client side), and more in practice to cover variance.

</details>

---

## Drill 2 (R): Which dashboard is lying?

Dashboard A shows 1,600 req/s. Dashboard B shows 640 requests in flight. Dashboard C shows a mean latency of 50 ms. Which numbers are mutually consistent? What is the implied latency?

<details><summary>Answer</summary>

Little's law: W = L / lambda = 640 / 1,600 = **0.40 s = 400 ms**. Dashboard C (50 ms) disagrees by a factor of 8. At least one of the three is wrong or measures a different boundary. Likely culprits: the latency panel measures only handler time (excluding queueing in the listen backlog or a proxy), or is a per-instance figure while the in-flight count is a fleet total, or the in-flight gauge includes idle keep-alive connections. The check needs no timing instrumentation, which is why it is useful: two counters imply the third.

</details>

---

## Drill 3 (E): SLO inversion on M/M/1

A single-threaded service has mean service time 5 ms (exponential). The SLO is p99 sojourn <= 100 ms. What is the highest arrival rate that meets it, and what is the mean latency there? What utilization is that?

<details><summary>Answer</summary>

M/M/1 sojourn time is exponential with rate mu - lambda, so p99 = 4.605 * E[S] / (1 - rho). Require 4.605 * 5 / (1 - rho) <= 100: 1 - rho >= 0.23025, so **rho <= 0.770**. mu = 200 req/s, so **lambda <= 153.95, about 153 req/s**. Mean latency at that point: 5 / 0.23025 = **21.7 ms**. The SLO is violated while the server is still 23% idle. Note how far this is from "one server does 200 req/s".

</details>

---

## Drill 4 (E): Operational laws and the saturation population

Each request costs 8 ms of application CPU (one core, one thread per request), five database queries of 3 ms each against a single-threaded database, and 1 ms of a cache. Users have a think time Z = 2 s.

(a) What is the service demand per resource and the bottleneck? (b) What is the maximum throughput of the system? (c) How many concurrent users saturate it? (d) What is the response time with 400 users? (e) You double the number of app servers. What changes?

<details><summary>Answer</summary>

(a) Demands D = V * S: application 8 ms, database 5 * 3 = **15 ms** (forced-flow: five visits per request), cache 1 ms. Total D = 24 ms. The database has the largest demand: it is the bottleneck.

(b) X_max = 1 / D_max = 1 / 0.015 = **66.7 req/s**.

(c) N* = (D + Z) / D_max = (0.024 + 2) / 0.015 = **135 users**.

(d) Above N*, R = N * D_max - Z = 400 * 0.015 - 2 = **4.0 s**. Check against the bound: X = N / (R + Z) = 400 / 6 = 66.7 req/s, consistent.

(e) Nothing, for throughput: the app tier is at 8 ms of a 15 ms bottleneck demand; it was only 53% as loaded as the database. Doubling app servers lowers the app's own queueing delay slightly but X_max stays 66.7 req/s. Scaling the stateless tier in front of a fixed bottleneck is an anti-pattern from the lesson. The fixes act on D_max: fewer queries per request (batching, caching), faster queries, or more database capacity.

</details>

---

## Drill 5 (E): Pool or split?

Service time is exponential with mean 20 ms (mu = 50 req/s). Total offered load is 160 req/s over 4 workers (rho = 0.8). Compare (i) one shared queue feeding 4 workers (M/M/4) with (ii) 4 independent queues each with one worker and load split evenly (4 x M/M/1).

<details><summary>Answer</summary>

(i) a = 160 / 50 = 3.2 Erlangs, c = 4. The Erlang B recurrence starting from B(1) = 3.2 / 4.2 = 0.762 and iterating to c = 4, then C = B / (1 - rho (1 - B)), gives Erlang C **C = 0.596** (probability of waiting). Wq = C / (c * mu - lambda) = 0.596 / (200 - 160) = **14.9 ms**, mean sojourn **34.9 ms**.

(ii) Each M/M/1 has lambda = 40, mu = 50, rho = 0.8: Wq = rho / (1 - rho) * E[S] = 4 * 20 = **80 ms**, sojourn **100 ms**.

Pooling cuts the mean wait by 5.4x and the mean sojourn by 2.9x at the same total hardware and load. The reason is that in (ii) a request can wait behind a long job while a neighbouring worker is idle. The same effect is why one connection pool per process beats one per thread, and why least-connections or power-of-two-choices beat random assignment.

</details>

---

## Drill 6 (E): Variability and burstiness

Single server, rho = 0.8, E[S] = 10 ms. (a) Mean wait with deterministic service, exponential service, and lognormal service with sigma = 1.2 (mean held at 10 ms). (b) With exponential service, what if arrivals are bursty with squared coefficient of variation c_a^2 = 4 (Kingman)?

<details><summary>Answer</summary>

Pollaczek-Khinchine: Wq = rho / (1 - rho) * (1 + c_s^2) / 2 * E[S]; rho / (1 - rho) = 4, so Wq = 40 ms * (1 + c_s^2) / 2.

(a) Deterministic c_s^2 = 0: **20 ms**. Exponential c_s^2 = 1: **40 ms**. Lognormal sigma 1.2: c_s^2 = e^(1.44) - 1 = 3.22, so Wq = 40 * 2.11 = **84.4 ms** (2.1x the M/M/1 value).

(b) Kingman: Wq ~ rho / (1 - rho) * (c_a^2 + c_s^2) / 2 * E[S] = 4 * (4 + 1) / 2 * 10 = **100 ms**, versus 40 ms for Poisson arrivals: **2.5x**, with no change in average load. Kingman is an approximation (best near rho -> 1), so treat 100 ms as an order-of-magnitude estimate. The point: smoothing arrivals (jitter on timers and retries, a queue in front) and stabilizing service times both buy latency at constant utilization.

</details>

---

## Drill 7 (E): Fan-out arithmetic

(a) A request fans out to 50 shards; each is slower than its SLO threshold with probability 1% (a p99 event). What fraction of requests are slow? (b) A page makes 40 independent backend calls with the same 1% slowness. What fraction of page loads see at least one slow call? (c) For the 50-shard request to be fast 99% of the time, which per-shard percentile must meet the threshold? (d) Why is the real number usually different?

<details><summary>Answer</summary>

(a) 1 - 0.99^50 = 1 - 0.605 = **39.5%**.

(b) 1 - 0.99^40 = **33.1%**.

(c) Need (1 - p)^50 >= 0.99, so 1 - p >= 0.99^(1/50) = 0.999799, that is the per-shard **p99.98** (slow probability 0.02%). Rule of thumb: fan-out n costs about log10(n) extra nines (here 1.7).

(d) Independence is assumed. Real slow events are correlated (same GC schedule, noisy neighbour, shared dependency, hot partition): correlation lowers the probability that a request hits *some* slow call, but makes the events fleet-wide and harder to hedge around. Measure it: draw n samples from a recorded latency file, take the max, repeat many times.

</details>

---

## Drill 8 (R): The average of p99s

Host A serves 9,000 req/s with p99 = 20 ms. Host B serves 1,000 req/s with p99 = 500 ms. (a) What is the "average p99"? (b) What can you say about the fleet p99?

<details><summary>Answer</summary>

(a) The mean of the two is 260 ms; the traffic-weighted mean is 0.9 * 20 + 0.1 * 500 = **68 ms**. Both are meaningless.

(b) Bounds only. By definition 1% of A's requests (0.9% of fleet traffic) exceed 20 ms, and at least 1% of B's requests (0.1% of fleet traffic) exceed 20 ms because B's p99 is 500 > 20; so at least 1.0% of the fleet exceeds 20 ms and the fleet p99 is **at least about 20 ms**. For the upper bound, at most 1% of B (0.1% of fleet) is above 500 ms plus at most 1% of A (0.9% of fleet) could also be above 500 ms, so at most 1.0% of the fleet exceeds 500 ms and the fleet p99 is **at most 500 ms**. Anywhere in [20, 500] ms is consistent with the data; neither 68 nor 260 is derivable. The only correct aggregation is merging the histograms (adding bucket counts) and reading the quantile from the merged histogram.

</details>

---

## Drill 9 (E): How long must a test run?

You need p99.9 from a service that you drive at 250 req/s. A rule of thumb: you want at least 100 samples above the quantile for roughly a 10% standard error on the tail mass (relative error about 1 / sqrt(k) for k tail samples). How many requests and how many minutes is that? And for 3% error?

<details><summary>Answer</summary>

Tail fraction is 0.1%, so k = 100 tail samples needs n = 100 / 0.001 = **100,000 requests**; at 250 req/s that is 400 s = **6.7 minutes** (excluding warm-up). For 3% error k = 1 / 0.03^2 = about 1,100, so about **1.1 million requests**, 4,400 s = **74 minutes**. Hence short tests cannot resolve p99.9, and a 1-minute window at 50 req/s (3,000 samples) has p99.9 determined by 3 samples. Report the spread over repeated runs rather than a single number. (This is an approximation: percentile estimation error also depends on the density of the distribution at the quantile, which is low in heavy tails and makes things worse.)

</details>

---

## Drill 10 (E): Coordinated omission by hand

A FIFO server takes exactly 5 ms per request. It freezes completely from t = 5 s to t = 7 s in a 20 s test. (a) A closed-loop client with 1 worker: how many requests, and what do p50, p99, p99.9 and the maximum look like? (b) An open-loop generator at 100 req/s measuring from the intended send time: how many requests, and what do p50, p90, p99 look like? (c) What fraction of the open-loop requests have latency above 20 ms?

<details><summary>Answer</summary>

(a) The worker sends one request at a time. It completes (20 - 2) / 0.005 = 3,600 requests outside the stall plus one request caught in it: **about 3,601 samples**. Exactly one sample is slow (about 2.0 s). p50 = p99 = p99.9 = **5 ms** (one slow sample in 3,601 is 0.03%, below the 0.1% needed to move p99.9); max = **about 2.0 s**.

(b) 2,000 requests are scheduled. Those arriving in the stall (200 of them) wait until t = 7 s and then are served in order: the request arriving at time t in [5, 7) has latency about 2 - 0.5 * (t - 5) s, falling from 2.0 s to 1.0 s. After the stall the backlog (200 requests) drains at (200 - 100) = 100 req/s net, taking 2 s: the request arriving at 7 + s has latency 1 - 0.5 s, from 1.0 s down to 0. Thus **p50 = 5 ms, p90 = about 1.0 s, p99 = about 1.9 s**.

(c) 200 (in the stall) + about 198 (during drain) = **about 398 of 2,000, about 20%**. The same server and the same stall: the closed loop reports a 5 ms p99, the open loop reports 1.9 s. (Numbers were recomputed with a short simulation of the FIFO recurrence: p90 = 1,010 ms, p99 = 1,910 ms, 398 slow requests.)

</details>

---

## Drill 11 (E): Drain time after a stall

A service with capacity 1,000 req/s stalls for 30 s (a failover) while arrivals continue. Compute the time to drain the backlog afterwards if the steady load is (a) 500, (b) 800, (c) 950 req/s.

<details><summary>Answer</summary>

Backlog = lambda * T. Drain rate = capacity - lambda. Time = lambda T / (capacity - lambda) = T * rho / (1 - rho).

(a) rho 0.5: 30 * 0.5 / 0.5 = **30 s** (backlog 15,000, drain rate 500/s). (b) rho 0.8: 30 * 4 = **120 s** (backlog 24,000, drain rate 200/s). (c) rho 0.95: 30 * 19 = **570 s** (9.5 minutes; backlog 28,500, drain rate 50/s).

During the drain every request pays queueing delay (up to backlog / capacity = 28.5 s right after the stall in case c). Headroom is also recovery speed: a 30-second incident at 95% utilization is a 10-minute incident for users.

</details>

---

## Drill 12 (E): Finite queue sizing

A service has 10 workers, 10 ms mean service time (capacity 1,000 req/s) and a queue of 50. (a) Maximum queueing delay (rough)? (b) At 1,500 req/s offered, what fraction is rejected and what is goodput? (c) At 2,000 req/s? (d) If the client timeout is 100 ms, is the queue length reasonable?

<details><summary>Answer</summary>

(a) A request that joins a full queue waits for about queue_len / c completion rounds of one service time each: 50 * 10 ms / 10 = **50 ms**, plus its own 10 ms service, so about 60 ms on average for the worst-placed accepted request, with a tail set by the service-time distribution.

(b) Rejected fraction is about 1 - capacity / offered = 1 - 1,000 / 1,500 = **33.3%** and goodput stays about **1,000 req/s**.

(c) 1 - 1,000 / 2,000 = **50%** rejected; goodput still about 1,000 req/s.

(d) Yes: the worst accepted request completes in about 60 ms plus service-time tail, within the 100 ms timeout, so there are no useless completions. A queue of 200 (200 ms wait) would exceed the timeout and waste work. Size queue_len from the wait budget: queue_len = wait_budget * c / S.

</details>

---

## Drill 13 (F): Congestion collapse timeline

Capacity is 1,000 req/s, offered load is 1,200 req/s (a 20% overload), the queue is unbounded FIFO and clients time out after 1 s without cancelling server work. (a) When does goodput collapse? (b) What is the goodput afterwards? (c) Name three mitigations and what each changes.

<details><summary>Answer</summary>

(a) The queue grows by 200 req/s. A request waits backlog / capacity; the wait reaches the 1 s timeout when the backlog is 1,000 requests: t = 1,000 / 200 = **5 s**. (General: timeout * capacity / (lambda - capacity).) With a 2 s timeout and capacity 500 vs offered 600 the same formula gives 10 s.

(b) After t = 5 s every request served has already waited more than 1 s, so it has timed out at the client by the time it completes: goodput is **about 0**, while throughput stays at 1,000 req/s (the server is 100% busy doing useless work). It does not recover until the offered load falls below capacity *and* the backlog drains (and retries make that worse).

(c) Bound the queue (reject at the door, so latency is capped and the rejected fraction is 1 - 1/1.2 = 17%); propagate deadlines so the server drops requests whose client has gone (work cancellation); serve LIFO or drop stale entries under overload (the newest requests are the ones still wanted). Also: shorter client timeouts with retry budgets, and autoscaling or priority shedding.

</details>

---

## Drill 14 (E): Fleet size from a measured X_slo

Forecast peak is 6,000 req/s, expected growth over the horizon is 30%. One instance meets the SLO up to X_slo = 240 req/s. Operate at 85% of X_slo, plus N+1. (a) How many instances? (b) What happens to per-instance load if one dies? (c) Does the plan survive a rolling deploy that takes down 10% of the fleet at once?

<details><summary>Answer</summary>

(a) Design load 6,000 * 1.3 = 7,800 req/s. Per instance at 85%: 240 * 0.85 = 204 req/s. N_load = ceil(7,800 / 204) = ceil(38.24) = **39**. N+1: **40** instances.

(b) With 40 running, each carries 7,800 / 40 = 195 req/s (81% of X_slo). After one failure: 7,800 / 39 = **200 req/s** each, **83% of X_slo**. Still within the SLO capacity.

(c) A 10% unavailability of 40 is 4 instances: 36 remain, 7,800 / 36 = **216.7 req/s**, **90% of X_slo**: inside X_slo but with a thin margin, and one unplanned failure during the deploy (35 remain, 222.9 req/s, 93%) leaves 7% margin. Since X_slo is the SLO limit, not saturation, the first thing to give past it is the tail. Prefer surge deploys (add before remove), smaller batches (for example 5%), or deploys outside peak.

</details>

---

## Drill 15 (E): Autoscaling threshold and the HPA rule

(a) The SLO-safe utilization (knee) is 0.75. Load can grow 8% per minute during a ramp. It takes 4 minutes from the metric crossing the threshold until new capacity serves traffic. What scale-out threshold keeps you below the knee? (b) Repeat for a flash ramp of 100% per minute. (c) A Kubernetes-style HPA has 10 replicas, a target of 60% CPU, and observes 90%. How many replicas does the ratio rule request?

<details><summary>Answer</summary>

(a) threshold <= rho_knee / (1 + g * L) = 0.75 / (1 + 0.08 * 4) = 0.75 / 1.32 = **0.568**, so about **0.55-0.57**. (Linear approximation of growth; for compounding growth use (1.08)^4 = 1.36 giving 0.55.)

(b) 0.75 / (1 + 1.0 * 4) = **0.15**. No sensible threshold works: running at 15% utilization to survive a 100%-per-minute ramp is not a plan. You need pre-provisioned headroom, scheduled scaling for known events, a bounded queue and load shedding, or a faster provisioning path (warm pool) that cuts L.

(c) desired = ceil(current * currentMetric / targetMetric) = ceil(10 * 90 / 60) = **15**. The rule is proportional: it is only stable if the metric responds to added replicas in the expected way, and its lag plus stabilization windows determine overshoot.

</details>

---

## Drill 16 (E): N+1 and the cost of small fleets

(a) 5 instances running at 70% utilization lose one. New utilization? (b) For 5 instances, what is the highest pre-failure utilization so that the survivors stay at or below 80%? (c) Same for 20 instances. (d) What does this say about running small fleets hot?

<details><summary>Answer</summary>

(a) u' = u * N / (N - 1) = 0.7 * 5 / 4 = **87.5%**.

(b) u * 5/4 <= 0.8, so u <= **0.64** (64%).

(c) u * 20/19 <= 0.8, so u <= 0.8 * 19/20 = **0.76** (76%).

(d) To tolerate one failure with a fixed survivor ceiling, a 5-instance fleet must run at 64% but a 20-instance fleet can run at 76%: small fleets pay a larger redundancy tax, and with a 2-instance fleet you can only run at 40% (0.8 / 2). Bigger pools also queue better (lesson 4.3), so both effects push small fleets to be inefficient. Zone-level failure is the same arithmetic with k = N / zones lost at once: u * N / (N - k).

</details>

---

## Drill 17 (E): Amdahl versus the USL

(a) A workload is 90% parallelizable. Speedup on 16 and 64 workers, and the limit? (b) A system fits USL with alpha = 0.03 and beta = 0.0004. Where does throughput peak, how high is the peak relative to one worker, and what is C(100)?

<details><summary>Answer</summary>

(a) S(n) = 1 / ((1 - p) + p / n). S(16) = 1 / (0.1 + 0.05625) = **6.4**. S(64) = 1 / (0.1 + 0.0140625) = **8.77**. Limit 1 / 0.1 = **10**. Going from 16 to 64 workers (4x the hardware) buys 1.37x.

(b) N* = sqrt((1 - alpha) / beta) = sqrt(0.97 / 0.0004) = **49.2** workers. C(N) = N / (1 + 0.03 (N - 1) + 0.0004 N (N - 1)). C(49) = 49 / (1 + 1.44 + 0.9408) = **14.49** (the peak; 14.49 at 50 too). C(100) = 100 / (1 + 2.97 + 3.96) = **12.61**: 100 workers do 13% *worse* than 49 (retrograde scaling), while C(16) = 10.35. Caution: with fewer than about six distinct N values a fit is unreliable; treat the result as a hypothesis to verify at one more N.

</details>

---

## Drill 18 (F): "CPU is 40% but the tail is awful"

A containerized service has a CPU limit of 1.0 CPU (quota 100 ms per 100 ms period) and runs 4 busy worker threads. Dashboards show 40% average CPU of the limit, p50 healthy, p99 = 90 ms against a 20 ms request time. Walk through it.

<details><summary>Answer</summary>

Hypothesis: CFS throttling. The 4 threads, when all runnable, burn the 100 ms quota in 100 / 4 = **25 ms** of wall time, then the whole cgroup is paused for the remaining **75 ms** of the period. A request that arrives or is mid-flight at the start of a pause waits up to 75 ms extra: 20 ms + 75 ms = 95 ms, matching the observed p99 of 90 ms. The *average* over a window hides this: busy for 25 ms, stopped for 75 ms looks like 25-40% usage over a minute. Evidence to collect: `nr_throttled` and `throttled_usec` in the container's `cpu.stat` increasing; per-second CPU at 1 s resolution hitting the limit; p50 flat while p99 is bimodal around 20 and 95 ms. Fixes: raise or remove the limit (use requests instead), reduce threads to what the quota supports, or cap concurrency. The lesson: saturation (throttle counters) is the early warning; utilization averages lag. This is the USE method: the resource is "CPU quota", its saturation metric is throttled time.

</details>

---

## Drill 19 (D): Diagrams to redraw from memory

Redraw, without looking: (a) the queueing model with arrival, queue, c servers, departures and rejections, labelling lambda, mu, c, rho, L, W; (b) the sequence diagram that shows coordinated omission; (c) the capacity-planning loop (seven steps). Then check against the answers.

<details><summary>Answer</summary>

(a) Queue model:

```mermaid
flowchart LR
    A["Arrivals: rate lambda<br/>(open: independent of server state)"] --> Q["Queue: capacity K or unbounded<br/>L_q = lambda * W_q"]
    Q --> S1["Server 1: mean service 1/mu"]
    Q --> S2["Server 2"]
    Q --> Sc["Server c"]
    S1 --> D["Departures: throughput X = lambda (stable)"]
    S2 --> D
    Sc --> D
    Q -. "full: 503 / drop (fraction about 1 - 1/rho when rho > 1)" .-> R["Rejected"]
```

Labels: rho = lambda / (c * mu); W = W_q + 1/mu; L = lambda * W (Little); capacity = c * mu.

(b) Coordinated omission:

```mermaid
sequenceDiagram
    participant G as Closed-loop generator
    participant S as Server
    G->>S: request at t=4.99 s
    S-->>G: reply (10 ms)
    G->>S: request at t=5.00 s
    Note over S: stall 5 s to 6 s
    S-->>G: reply after about 1000 ms (one slow sample)
    Note over G: requests intended between 5 s and 6 s were never sent, so were never measured
```

Fix: schedule requests on a clock (open loop) and measure from the intended send time; count what the generator could not send (`dropped_client`).

(c) Capacity planning loop: (1) define SLI and SLO; (2) model workload: mix, peak-to-average, growth; (3) measure X_slo per instance by breakpoint test; (4) compute fleet = ceil(peak * (1 + growth) / (X_slo * target fraction)); (5) add headroom: latency, N+1, deploy, burst; (6) validate with a fleet test at peak, one instance removed; (7) re-forecast quarterly and after launches. Arrow from 7 back to 2.

</details>

---

## Drill 20 (F): Retry storm arithmetic

A request passes through three services, A calls B calls C. Each caller makes up to 3 attempts (1 try plus 2 retries) when it gets an error or timeout. C starts failing because of a 30% slowdown and a 1 s timeout. (a) Worst-case offered load multiplier at C? (b) With a per-caller retry budget of 10% extra attempts, what is the worst case? (c) Why does the system stay down after C recovers?

<details><summary>Answer</summary>

(a) Attempts multiply across retrying hops: A makes up to 3 attempts at B, and each attempt makes up to 3 attempts at C: 3 * 3 = **9** at C per request that reaches A. If the user's own client also retries (a third retrying hop in front of A), it is 3^3 = **27**. The lesson's statement is up to 3x per layer.

(b) A 10% retry budget caps each layer at 1.1x, so the worst case is 1.1^2 = **1.21** for two retrying hops and 1.1^3 = **1.33** for three layers.

(c) Retries keep C's offered load above its capacity even after the root cause (the slowdown) is gone, so its queues never drain, and requests that eventually complete are already timed out: goodput near zero with full load. This is a metastable failure (Bronson et al., 2021): the sustaining effect (retries plus queueing) is stronger than the trigger. Escapes: shed load at C (bounded queue), disable retries or cut the budget, circuit breakers, exponential backoff with jitter, one retry layer only.

</details>
