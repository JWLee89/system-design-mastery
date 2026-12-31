# Module 02: Performance, Queueing Theory and Load Testing

Prerequisites: module 01 vocabulary (latency, throughput, SLO), comfort with logarithms and exponentials, Docker, and a built `sdm` binary (`cd tools && cargo build --release`). Time: 7-8 days at 1.5-3 hours per day.

Every later module (caching, sharding, replication, queues, rate limiting, autoscaling) is an answer to a performance problem. If you cannot predict how a system behaves as load rises, you cannot tell which of those answers you need, or whether the one you built worked. This module gives you the physics: a handful of laws and formulas that predict behaviour, plus the measurement discipline to check the prediction against a real process.

---

## 1. Why this matters: what goes wrong without it

Four production incidents, all caused by missing the material in this module:

1. **"CPU is only 70%, why is it slow?"** The team sizes a fleet to 70% average CPU "for safety". At that utilization a single-queue, exponential-service resource already has a mean sojourn time of about 3.3x its service time, and its p99 is about 15x. Tail latency breaches the SLO every afternoon at the traffic peak. Nobody had computed what 70% means.
2. **The load test that passed.** The test harness used 200 threads in a loop: send request, wait for response, repeat. During a 2 second garbage-collection stall on the server, the harness sent almost nothing, recorded one slow sample per thread, and reported p99 = 12 ms. Production users, who do not politely wait for each other, experienced two seconds of timeouts. This is **coordinated omission** (section 7) and it makes load tests report fiction.
3. **The fan-out cliff.** A search page calls 100 backend shards. Each shard has p99 = 100 ms, which the team considered excellent. 1 - 0.99^100 = 63% of search requests wait for at least one slow shard. The user-visible median is the shard p99. (Dean and Barroso, "The Tail at Scale", CACM 2013, open with this arithmetic.)
4. **The retry storm.** A dependency slows by 30%. Clients time out at 1 s, retry 3 times, across 3 layers of services. Offered load to the dependency multiplies by up to 3x per layer (27x for three layers in the worst case), the queue never drains, and the system stays down after the original trigger is gone. This class is called **metastable failure** (Bronson et al., "Metastable Failures in Distributed Systems", HotOS 2021).

Common root: people reason with averages and linear intuition about a system that is nonlinear and stochastic. Queueing theory is the minimum mathematics that captures the nonlinearity.

---

## 2. Mental model: a queue in front of servers

Every service, thread pool, connection pool, disk, lock and network link is the same abstract object.

```mermaid
flowchart LR
    A["Arrivals<br/>rate lambda (req/s)<br/>(open: independent of server)"] --> Q["Queue (waiting room)<br/>capacity K or unbounded<br/>discipline: FIFO / LIFO / priority"]
    Q --> S1["Server 1<br/>service time S"]
    Q --> S2["Server 2"]
    Q --> Sc["Server c"]
    S1 --> D["Departures<br/>throughput X"]
    S2 --> D
    Sc --> D
    Q -. "queue full" .-> R["Rejected (503, drop)"]
```

Definitions used throughout (memorize these; confusing them is the most common error):

| Term | Symbol | Meaning | Unit |
|---|---|---|---|
| Arrival rate | lambda | Requests offered per unit time | req/s |
| Service time | S (mean E[S]) | Time a server spends on one request, excluding waiting | s |
| Service rate | mu = 1/E[S] | Requests one server can finish per unit time when never idle | req/s |
| Servers | c | Parallel workers (threads, cores, connections, replicas) | count |
| Capacity | c * mu | Maximum sustainable throughput | req/s |
| Utilization | rho = lambda / (c * mu) | Fraction of server-time that is busy | 0..1 |
| Offered load | a = lambda / mu | Average number of busy servers (Erlangs) | servers |
| Wait time | Wq | Time spent in the queue | s |
| Sojourn / response time | W = Wq + S | Total time in system. This is what the client feels (plus network) | s |
| Number in system | L | Average requests queued plus in service | count |
| Throughput | X | Completions per unit time. For a stable system X = lambda | req/s |
| Goodput | | Throughput of *useful* completions (within deadline, not an error) | req/s |

**Latency, throughput, concurrency** are three views of one system, tied together by Little's law (next section). Latency is time per request. Throughput is requests per time. Concurrency is requests simultaneously in flight. You can raise throughput by cutting latency or by raising concurrency, but concurrency only helps until some resource saturates, after which extra concurrency becomes extra queue and extra latency at constant throughput.

Analogy: a toll plaza. Throughput is cars per minute through the gates, latency is one car's time from queue entry to exit, concurrency is cars on the plaza. Cars arriving faster than the gates can serve make the queue grow without bound, and cars arriving *in clumps* make a queue even when average arrivals are below capacity. That last effect (variability creates queueing) is what intuition misses.

---

## 3. Little's law and the operational laws

### 3.1 Little's law

**L = lambda * W**: the long-run average number of items in a system equals the long-run average arrival rate times the average time each item spends in the system. Proven by John Little in 1961 ("A Proof for the Queuing Formula: L = lambda W", Operations Research). The conditions are weak: the system must be stable (arrivals in the long run equal departures) and you must measure the same boundary for L, lambda and W. It holds for *any* arrival distribution, *any* service distribution, *any* scheduling discipline and any number of servers. That generality is why it is the most useful tool you have.

It applies to any boundary you draw:

| Boundary | L is | W is |
|---|---|---|
| Whole service | in-flight requests (concurrency) | response time |
| Just the queue | queue depth | queueing delay Wq |
| Just the servers | busy servers (= rho * c) | service time S |
| A connection pool | connections checked out | time a connection is held |

**Worked examples (all approximate, assumptions stated):**

* A service handles 2,000 req/s at a mean latency of 50 ms. In-flight requests: L = 2000 * 0.05 = **100**. If each worker thread handles one request at a time you need at least 100 threads, and more to absorb variance. If the DB connection pool holds 20 connections and each request holds a connection for 8 ms of its 50 ms: connections in use = 2000 * 0.008 = **16**, which is 80% of the pool. At that utilization the pool itself has queueing delay (section 4). A pool of 20 looks fine on average and is a latent bottleneck.
* You see 400 requests in flight at 1,000 req/s. Mean latency is 400/1000 = **400 ms**, whatever the code claims. Little's law lets you compute latency from two counters, with no timing instrumentation at all, and it is how you cross-check your metrics (if `in_flight`, `rps` and `latency` disagree, one of them is wrong).
* Max throughput given a concurrency cap: a client with 64 connections to a server that takes 20 ms per request can do at most 64 / 0.020 = **3,200 req/s** no matter how fast the server's CPUs are. Per-connection latency caps throughput; this is why high-latency links need more parallelism (the bandwidth-delay product is Little's law).

Counter-example to keep you honest: Little's law is about *averages over a long interval of a stable system*. During a ramp or an overload the system is not stable, L grows without bound, and L = lambda W applied over a short window can mislead. Use it on steady-state windows.

### 3.2 The other operational laws (Denning and Buzen, 1978)

These are bookkeeping identities, true of any measured interval, derived without probability assumptions ("The Operational Analysis of Queueing Network Models", ACM Computing Surveys, 1978).

* **Utilization law**: U = X * S. A resource that serves 400 req/s at 2 ms each is 80% busy. This is how you estimate utilization when you cannot measure it directly.
* **Forced-flow law**: if each request makes V visits to a resource, X_resource = V * X. One page view that triggers 5 DB queries multiplies DB throughput by 5.
* **Service demand**: D = V * S is the total time one request spends *being served* at a resource. The resource with the largest D is the **bottleneck**, and system throughput is bounded by 1 / D_max.
* **Interactive response time law** (closed systems, N users, think time Z): R = N / X - Z, equivalently X = N / (R + Z). With D the sum of all demands and D_max the bottleneck demand, throughput obeys X <= min(N / (D + Z), 1 / D_max), and the two bounds cross at the **saturation population** N* = (D + Z) / D_max. Below N* adding users scales throughput linearly; above N* adding users only adds queueing delay: R rises by about D_max per added user.

Example: a service has D = 40 ms total demand, bottleneck D_max = 25 ms (a database), think time Z = 1 s. Saturation at N* = 1.04 / 0.025 ~ **42 concurrent users**, max throughput 1/0.025 = **40 req/s**. At 200 users, R ~ N * D_max - Z = 200 * 0.025 - 1 = **4 s**. This is back-of-envelope, and it is how you sanity-check a load test result before believing it.

---

## 4. Utilization and the hockey stick

### 4.1 M/M/1: the formulas to know cold

Notation (Kendall): A/S/c means arrival process / service-time distribution / number of servers. **M** = Markovian = Poisson arrivals or exponential service. **D** = deterministic. **G** = general. A trailing /K adds a system capacity limit.

For **M/M/1** (Poisson arrivals at lambda, exponential service at mu, one server, unbounded FIFO queue, rho = lambda/mu < 1):

* P(n in system) = (1 - rho) * rho^n. P(server busy) = rho.
* L = rho / (1 - rho). Lq = rho^2 / (1 - rho).
* Mean sojourn **W = 1 / (mu - lambda) = E[S] / (1 - rho)**.
* Mean wait Wq = rho * E[S] / (1 - rho).
* The sojourn time is exponentially distributed with rate (mu - lambda), so the p-quantile is **-ln(1 - p) * E[S] / (1 - rho)**. For p99 that is **4.605 * E[S] / (1 - rho)**; for p99.9 it is 6.908 * E[S] / (1 - rho).

Memorize the multiplier 1/(1-rho):

| rho | Mean W / E[S] | Mean queue length Lq | p99 W / E[S] (M/M/1) |
|---|---|---|---|
| 0.10 | 1.11 | 0.01 | 5.1 |
| 0.50 | 2.0 | 0.50 | 9.2 |
| 0.70 | 3.3 | 1.6 | 15.4 |
| 0.80 | 5.0 | 3.2 | 23 |
| 0.90 | 10 | 8.1 | 46 |
| 0.95 | 20 | 18 | 92 |
| 0.99 | 100 | 98 | 460 |

Check the table against the simulator in a few minutes (section 12, and `sdm sim queue`). Note what it says: going from 50% to 90% utilization multiplies latency by 5, and from 90% to 99% multiplies it by 10 again. The curve is the **hockey stick**: nearly flat, then a knee, then vertical.

```
latency / E[S]
 100 |                                                    *
  50 |                                                 *
  20 |                                          *
  10 |                                    *
   5 |                           *
   2 |        *      *     *
   1 +--*--+--+-----+-----+-----+-----+-----+-----+-----+--> rho
     0.0  0.2    0.4   0.5   0.6   0.7   0.8   0.9   0.95
```
(M/M/1 mean response; the knee sits around 0.7-0.8, depending on how much latency growth you tolerate.)

**Why is it nonlinear?** At high utilization the server almost never idles, so time lost to a burst is rarely recovered: the queue is a random walk with a barrier at zero, and when the drift toward the barrier (spare capacity, 1 - rho) is small it spends long stretches far from it. Expected queue length scales like 1/(1 - rho), not like 1.

**Corollary: utilization is not a safety margin you can spend.** Capacity is not "the point where the server is 100% busy", it is the point where latency stays inside the SLO, which is at a utilization determined by the service-time distribution and the SLO. For exponential service and an SLO of p99 <= 10 * E[S] on a single queue: 4.605/(1-rho) <= 10 gives rho <= 0.54.

### 4.2 Variability: M/G/1 and Kingman

M/M/1 assumes exponential service (coefficient of variation c_s = 1). Real service times vary more or less. The **Pollaczek-Khinchine formula** for M/G/1 gives mean wait exactly:

**Wq = (rho / (1 - rho)) * ((1 + c_s^2) / 2) * E[S]**, where c_s^2 = Var[S] / E[S]^2.

* Deterministic service (c_s = 0): wait is **half** of M/M/1. This is why constant-time work (fixed-size batches, cached lookups) queues better.
* Lognormal service with sigma = 1: c_s^2 = e^(sigma^2) - 1 = 1.72, so wait is 1.36x M/M/1. With sigma = 1.5: c_s^2 = 8.5, wait is **4.7x** M/M/1. Heavy-tailed service times (a few huge requests among many small ones) are the dominant reason real systems have worse queueing than textbook M/M/1.
* If service times are heavy tailed, **one slow request blocks everything behind it** in a FIFO queue (head-of-line blocking). Mitigations: separate pools for slow and fast request classes, shortest-job-first approximations, timeouts and cancellation.

For general arrivals and service, **Kingman's formula** (1961) is the standard heavy-traffic approximation for G/G/1:

**E[Wq] ~ (rho / (1 - rho)) * ((c_a^2 + c_s^2) / 2) * E[S]**,

where c_a^2 is the squared coefficient of variation of inter-arrival times. Poisson arrivals have c_a^2 = 1. Bursty arrivals (batches, cron stampedes, synchronized retries) have c_a^2 >> 1, and waiting scales linearly with it. Three levers fall out: lower rho (more capacity), lower c_s (stabilize service times), lower c_a (smooth the arrivals: queues in front of the system, rate limiting, jitter on retries and timers). It is an approximation: it is accurate as rho -> 1 and rough elsewhere.

### 4.3 M/M/c, Erlang C, and why pooling wins

With c identical servers sharing **one** queue (M/M/c), a = lambda / mu, rho = a / c < 1. The probability that an arrival has to wait is the **Erlang C formula** (A. K. Erlang's telephony work, 1917 onward):

**C(c, a) = [ (a^c / c!) * (1 / (1 - rho)) ] / [ sum_{k=0}^{c-1} a^k / k! + (a^c / c!) * (1 / (1 - rho)) ]**

and then:

* Mean wait **Wq = C(c, a) / (c * mu - lambda)**.
* Conditional on waiting, the wait is Exp(c*mu - lambda). Tail: **P(Wq > t) = C(c, a) * e^(-(c*mu - lambda) * t)**.
* Mean sojourn W = Wq + 1/mu.

Computing it directly overflows factorials. Use the Erlang B recurrence B(0) = 1, B(k) = a * B(k-1) / (k + a * B(k-1)) and then C = B / (1 - rho * (1 - B)). The Rust snippet in section 12 does exactly that.

**Intuition for Erlang C.** The probability that all c servers are busy at a random instant is roughly the chance that the number of simultaneously active requests (about Poisson with mean a) is at least c. As c grows with rho fixed, the number-in-system distribution concentrates around a = rho * c with standard deviation about sqrt(a), so reaching c requires deviating by (1 - rho) * c / sqrt(rho * c) standard deviations, which grows like sqrt(c). Larger pools have both a lower chance of all servers being busy and a faster drain once they are. This is the **economy of scale in queueing**.

Concrete numbers (service time 10 ms, rho = 0.9, from the Rust simulation in this module; approximate):

| Setup | Mean wait | P(wait > 0) |
|---|---|---|
| 1 server, one queue (M/M/1) | 90 ms | 0.90 |
| 4 servers, one shared queue (M/M/4) | 19.7 ms | 0.79 |
| 16 servers, one shared queue (M/M/16) | 3.7 ms | 0.59 |
| 4 servers, **four separate M/M/1 queues**, each at 0.9 | 90 ms | 0.90 |

The last row is the important comparison: splitting load across independent queues forfeits all the pooling gain. **A single shared queue feeding c servers beats c queues each feeding one server**, which is the theoretical reason behind: work-stealing schedulers, one connection pool shared across a process rather than per-thread pools, "least-connections" or power-of-two-choices load balancing instead of random/round-robin (module 03), and supermarket checkouts that use a single serpentine line.

**Square-root staffing** (Halfin-Whitt regime, stated approximately): to keep P(wait) at a target, provision c ~ a + beta * sqrt(a), where beta of about 1-2 gives a modest wait probability. The safety margin grows like sqrt(a), not linearly: large pools can run hotter. At a = 4 (about 4 servers' worth of load) c = 6-8 is sensible (rho 50-67%); at a = 400, c ~ 420-440 suffices (rho ~ 91-95%). Large shared pools, such as a big autoscaled fleet behind a good balancer, are efficient; small ones (2 pods) must run cold.

**Caveat on pooling:** the gain applies to *queueing* delay. Tail latency of the *service time itself* is not improved by pooling: at c = 8, S = 20 ms exponential, p99 sojourn is ~92 ms at 50% utilization and ~102 ms at 80% (simulation, approximate). The p99 floor is the service-time distribution: 4.6 * S. Pooling only removes the *added* queueing term.

### 4.4 Finite queues, rejection and goodput

Real systems have bounded queues (listen backlog, thread pool queue, `queue_len` in `sdm backend`). That is the **M/M/c/K** model: K is the total capacity (c in service plus K - c waiting). Consequences:

* **Latency is bounded**: worst-case wait about (K - c) * S / c. Choose the queue length to hit a *wait budget*, not "some big number".
* Overload becomes **rejections**, not unbounded latency. For large K and offered load rho > 1, throughput saturates at capacity and the rejected fraction approaches **1 - 1/rho**: at 120% offered load about 17% of requests are rejected, at 200% about 50%. The served requests keep a bounded latency.
* Unbounded queue at rho > 1: latency grows linearly forever (queue length grows by (lambda - c*mu) per second). If clients time out, the server keeps working on requests nobody is waiting for: **throughput stays at capacity but goodput falls to zero**. This is congestion collapse, and the reason that load shedding at the edge (fail fast with 503, honour deadlines, drop stale queue entries or serve LIFO under overload) beats deep queues. Meta's "Fail at Scale" (Ben Maurer, ACM Queue, 2015) describes controlled delay queuing and adaptive LIFO for exactly this; CoDel (Nichols and Jacobson, "Controlling Queue Delay", ACM Queue, 2012) is the same idea for network buffers.

| Queue policy under overload | Latency of served requests | Error rate | Goodput | Use when |
|---|---|---|---|---|
| Unbounded FIFO | grows without bound | none until timeouts, then total | collapses once wait exceeds client timeout | never in front of a service with timeouts |
| Bounded FIFO, reject when full | bounded by K * S / c | = overload fraction | stays at capacity | default for interactive traffic |
| Bounded LIFO (newest first) | newest requests fast; oldest starve | overload fraction (old ones time out) | stays at capacity | user-facing, stale requests are worthless |
| No queue (reject at c in flight) | = S | highest | at capacity | when queueing delay costs more than a retry elsewhere |

---

## 5. Why tail latency dominates

### 5.1 Percentiles, not means

The mean of a latency distribution hides exactly what users complain about. Latency distributions are right-skewed with long tails (lognormal, bimodal because of cache hit versus miss, with spikes from GC, retries, lock contention and disk). Rules:

1. **Report p50, p90, p99, p99.9 and max.** The mean is only useful in Little's law.
2. **Never average percentiles.** The p99 of a fleet is not the mean of per-host p99s. If host A serves 1,000 req/s with p99 = 10 ms and host B serves 10 req/s with p99 = 900 ms, the average p99 is 455 ms, and the fleet p99 is about 10 ms (B contributes ~1% of traffic). Aggregate by **merging histograms** (adding bucket counts; the Rust snippet in section 12 does this) and compute quantiles from the merged histogram.
3. **Percentile of what?** per request, per user session, per page. A page with 40 requests sees at least one p99 event in 1 - 0.99^40 = **33%** of page loads. Users experience the tail of the *composition*, so SLOs for sub-requests must be tighter than the user-visible SLO.
4. **Window size matters.** p99 over a 1-minute window at 50 req/s uses 3,000 samples, so p99.9 is determined by 3 samples. To estimate p99.9 with any stability you need at least tens of thousands of samples per measurement window, and you should report run-to-run variation (section 10).
5. **Failed requests are latency samples too.** A server that instantly returns 500 for everything has a spectacular p50. Always report latency *and* error rate together, and compute latency percentiles for successes and for all requests separately.

### 5.2 Fan-out amplification

If one request fans out to n independent sub-requests and must wait for all of them, and each sub-request is "slow" with probability p, then

**P(request is slow) = 1 - (1 - p)^n**.

| p (per call) | n = 1 | n = 10 | n = 100 | n = 1000 |
|---|---|---|---|---|
| 0.01 (p99 event) | 1% | 9.6% | **63.4%** | 99.996% |
| 0.001 (p99.9 event) | 0.1% | 1.0% | 9.5% | **63.2%** |
| 0.0001 (p99.99 event) | 0.01% | 0.1% | 1.0% | 9.5% |

To keep the *composed* request within its bound 99% of the time, each of n sub-calls must meet the bound with probability 0.99^(1/n): n = 10 needs per-call 99.9% (p99.9), n = 100 needs 99.99%, n = 1000 needs 99.999%. Rule of thumb: **fan-out of n pushes you out by about log10(n) nines**.

Two caveats a staff engineer states unprompted:

* The formula assumes independence. Real slowness is correlated (shared GC schedule, shared noisy neighbor, shared deploy, the same hot partition). Positive correlation *reduces* the fan-out penalty for the tail event but makes the events system-wide and hard to hedge. Measure the correlation; do not assume.
* The composed latency is the *max of n draws*; compute it empirically by drawing n samples from a recorded latency file and taking the max, 100k times.

**Mitigations (Dean and Barroso 2013, plus later practice):**

| Technique | Mechanism | Cost | Failure mode |
|---|---|---|---|
| Hedged requests | Send a duplicate to another replica after a delay of about the p95 of the single-call latency; take first response | about +5% load for the tail it removes | Raises load exactly when the system is slow; needs idempotent reads; cancel the loser |
| Reduce fan-out | Fewer shards per query, better partitioning, caching | Design change | Hot partitions |
| Eliminate sources of variability | Isolate batch from interactive, avoid GC pauses, cap background work | Engineering time | Never complete |
| Backup after timeout, with a budget | Hedge only when a retry budget allows (for example 10% extra) | Bounded | Budget exhaustion during incidents |

---

## 6. Open versus closed workload models

A load generator *must* match how the real world generates work. Two idealized models:

| | **Closed** | **Open** |
|---|---|---|
| Who generates load | N users in a loop: send, wait for response, think Z seconds, repeat | An independent arrival process at rate lambda, regardless of the server's state |
| Concurrency | Bounded by N | Unbounded (system decides) |
| Server slows down | Offered load **drops** (self-throttling) | Offered load unchanged; queue grows |
| Max response time | About N * D_max (finite) | Unbounded when rho >= 1 |
| Real example | Batch job with a fixed worker pool, a fixed set of internal clients, a connection-pooled client with a hard concurrency limit | Public internet traffic: users do not know your server is slow and arrive anyway |
| Tool style | Threads in a loop (`ab`, `wrk` with N connections, many naive scripts) | Scheduled arrivals (`wrk2`, `sdm load`, Gatling open injection, k6 `constant-arrival-rate` executor) |

Schroeder, Wierman and Harchol-Balter ("Open Versus Closed: A Cautionary Tale", NSDI 2006) show that the two models give *qualitatively different* conclusions about response time under the same nominal load, and that the choice changes which scheduling policy looks best. They also propose a **partly-open** model: users arrive as an open process, then each user runs a closed session (a number of requests with think times) and leaves. Most web workloads are partly-open, and for a public web service the arrival process of *sessions* is open.

Decision rule: if the population of clients is effectively unbounded and independent of your latency (public traffic), use **open**. If a fixed set of workers is the real situation (a thread pool in another service, a bounded batch), closed is correct *for that client*, but then you must still think about what the server sees when 50 such clients exist. When uncertain, use open, because it fails safe: it reveals queueing instead of hiding it.

---

## 7. Coordinated omission

**Coordinated omission** (a term from Gil Tene, author of HdrHistogram, in his talk "How NOT to Measure Latency") is the measurement error in which the load generator, by waiting for a slow response before sending the next request, *omits* the requests that would have been sent (and would have suffered) during the stall. The measurement system coordinates with the system under test to hide the problem.

```mermaid
sequenceDiagram
    participant G as Closed-loop generator (1 worker)
    participant S as Server (stalls 1 s at t=5)
    Note over G,S: Intended schedule: one request every 20 ms
    G->>S: req @ 4.99 s
    S-->>G: response after 10 ms
    G->>S: req @ 5.00 s
    Note over S: stall until 6.00 s
    S-->>G: response after 1000 ms (ONE slow sample recorded)
    G->>S: req @ 6.00 s
    Note over G: ~49 requests that should have been sent between 5.00 and 6.00 s were never sent, never measured
```

**Mechanism with numbers.** One FIFO server, 10 ms service time, frozen for 1 s in a 10 s run. A closed-loop client (one outstanding request) completes ~900 requests, of which **one** is slow. Its p99 is 10 ms and p99.9 is 1000 ms. An open-loop generator at 50 req/s schedules 500 requests. Fifty of them arrive during the stall, and the backlog needs a further ~100 requests to drain (the server catches up at 10 ms per request versus a 20 ms arrival interval), so roughly **150 of 500 requests (30%)** have latency between 20 ms and 1 s. Its p99 is ~970 ms. The *same server*, the same stall: one tool says "p99 = 10 ms", the other says "p99 = 970 ms". (The Rust program in section 12 reproduces this.)

**The fix has two parts**, and both are required:

1. **Schedule requests on a clock** (open loop), independent of responses.
2. **Measure latency from the intended send time**, not from the actual send time. If the generator itself falls behind (cannot send on schedule), the time spent waiting to send is part of the latency, since a real user would have been waiting.

`sdm load http` does both: it is open-loop, it measures from the intended send time, and it counts `dropped_client` when the `--concurrency` cap prevents a scheduled request from being sent. **A nonzero `dropped_client` means the generator (or its concurrency cap) is the bottleneck and the run is not a valid measurement of the server at that rate**; raise `--concurrency`, or use a second generator host.

HdrHistogram's `recordValueWithExpectedInterval` synthesizes the missing samples after the fact; it is a post-hoc patch. Prefer fixing the generator.

Counter-example (when closed loop is right): if the real client is a single-threaded batch job that really does wait for each response, then closed-loop measurements *are* its experience, and the stall costs it exactly what the closed-loop test shows (throughput). The error is in using a closed generator to predict what *independent users* experience.

---

## 8. Saturation: USE, RED and the golden signals

You find bottlenecks by checking every resource and every service systematically instead of guessing.

**USE method** (Brendan Gregg, for *resources*): for every resource, check **U**tilization (fraction of time busy), **S**aturation (extra work queued, that is, the degree to which the resource has more demand than it can service), and **E**rrors. Resources include hardware (CPU, memory, disk, NIC) and *software* resources (thread pools, connection pools, file descriptors, locks, listen queues). **RED method** (Tom Wilkie, for *services*): **R**ate, **E**rrors, **D**uration (as a distribution). The Google SRE book's **four golden signals** are latency, traffic, errors, saturation.

| Resource | Utilization | Saturation | Errors |
|---|---|---|---|
| CPU | % busy per core (watch the hottest core, not the average) | run-queue length above core count; cgroup `nr_throttled` / `throttled_usec` in `cpu.stat` | machine-check errors (rare) |
| Memory | used vs available (not "free") | swapping, page-scan rate, GC time share, OOM kills imminent | OOM kills, allocation failures |
| Disk | % time busy, throughput vs device limit | average queue length, `await` rising above device service time | I/O errors |
| Network | throughput / link bandwidth | drops, retransmits, TCP send buffer full, listen backlog overflows | resets, CRC errors |
| Thread or connection pool | in_use / max | callers waiting, queue depth, wait time | timeouts to acquire, rejections |
| Lock | held fraction of time | threads blocked | deadlock aborts |
| Service (RED) | Rate | Duration rising at constant rate | Error rate (5xx, timeouts) |

Important details:

* **Utilization is a time average, so the window hides saturation.** A CPU at 50% over 60 s can be 100% busy for 30 s and idle for 30 s (c_a^2 huge). Look at 1 s resolution or at saturation metrics.
* **Average across cores hides one hot core**: a single-threaded component pins one core of 16 at 100%, which the fleet dashboard shows as 6%.
* **Container CPU limits throttle.** With a CFS quota the kernel gives a cgroup `quota` microseconds of CPU per `period` (default 100 ms). A 1.0-CPU limit with 4 busy threads exhausts the quota in 25 ms of wall time and the process is paused for the remaining 75 ms. Average CPU says 40%, tail latency says 75 ms stalls. Check `nr_throttled`.
* **Saturation is the early warning; utilization is the lagging one.** Nonzero sustained queue depth at the bottleneck resource is the definition of "at the knee".
* **Triage order**: (1) errors (are we failing?), (2) saturation at each tier from the user inward, (3) utilization to find which resource, (4) then profile code.

```mermaid
flowchart TD
    A["SLO burning: p99 up or errors up"] --> B{"Errors rising?<br/>5xx, timeouts, rejections"}
    B -- yes --> C["Which tier rejects/times out?<br/>check queue depth and pool saturation"]
    B -- no --> D{"Rate above tested capacity<br/>or p50 rising too?"}
    D -- "p50 and p99 up" --> E["Capacity: bottleneck resource at knee.<br/>USE on each resource"]
    D -- "p99 only" --> F["Variability: GC, throttling, one slow dependency, hot key, retries.<br/>check per-instance p99 and correlation"]
    C --> G["Shed load, add capacity, or fix the downstream"]
    E --> G
    F --> H["Hedge, isolate, remove source of variance"]
```

---

## 9. Scaling laws: Amdahl and the Universal Scalability Law

### 9.1 Amdahl's law

If a fraction p of a task parallelizes perfectly over n workers and the rest (1 - p) is serial, speedup is

**S(n) = 1 / ((1 - p) + p / n)**, with the hard limit **1 / (1 - p)** as n goes to infinity.

With p = 0.95: S(8) = 5.9, S(64) = 15.4, S(1024) = 19.6, and the asymptote is **20**. Doubling hardware from 64 to 128 cores buys about 1.2 times, not 2 times. (Amdahl, "Validity of the single processor approach to achieving large scale computing capabilities", AFIPS 1967.) In services the "serial fraction" is a single lock, a single-writer database primary, a single sequence generator, a global cache invalidation channel, or a leader. Whenever one component handles every request, its demand D_max sets 1 / D_max as the ceiling, by the operational laws above.

### 9.2 Universal Scalability Law (Neil Gunther)

Amdahl says throughput saturates. Real systems often get *worse* beyond a point because workers must coordinate. Gunther's USL (introduced in 1993 and developed in *Guerrilla Capacity Planning*, 2007) adds a coherency term:

**C(N) = N / (1 + alpha * (N - 1) + beta * N * (N - 1))**

* **alpha**: contention (serialization), the Amdahl term.
* **beta**: coherency (crosstalk) cost, quadratic in N: every worker must agree with every other (cache-line ping-pong, distributed lock traffic, gossip).
* Throughput peaks at **N* = sqrt((1 - alpha) / beta)** and *declines* afterwards ("retrograde scaling").

Example: alpha = 0.05, beta = 0.001. Relative capacity C(16) = 8.0, C(31) = 9.0 (peak, N* = 30.8), C(64) = 7.8. Adding workers past 31 makes it slower. This is not a curiosity: many databases with a fixed lock manager or buffer pool show throughput falling as client connections rise past a few multiples of core count, which is why connection poolers (PgBouncer, module 04) cap *active* connections far below the number of clients (HikariCP's pool-sizing guide cites (2 x cores) + spindles as a starting point, far below hundreds; measure on your hardware).

**How to use it:** run the *same* test at N = 1, 2, 4, 8, ... workers (or load levels), record throughput, fit alpha and beta (non-linear regression; for a quick fit transform the equation so it is a quadratic in (N - 1)). Then the fit predicts where scaling stops, and the *sign and size* of alpha and beta tells you whether to attack serialization or crosstalk. Treat the fitted curve as a hypothesis to test at one more N, not as truth; with fewer than about 6 data points a fit is unreliable.

---

## 10. Load test design

A load test is an experiment: a hypothesis, controlled variables, a measurement plan, and a verdict. **Write the hypothesis before the run** (for example "p99 stays under 200 ms up to 800 req/s, with 0 errors; the knee is at about 900 req/s").

### 10.1 The test types and what each answers

| Type | Load shape | Duration | Question answered | Typical finding |
|---|---|---|---|---|
| Baseline / load | Expected peak, constant | 10-30 min steady | Do we meet SLOs at the expected peak? | slow queries, misconfigured pools |
| Ramp / step | Increase every few minutes by a fixed step | 30-60 min | Where is the knee? What degrades first? | knee at 70% of "max" |
| Stress | Beyond expected peak, to failure | until failure | How does it fail: gracefully (503s) or catastrophically (collapse)? | unbounded queues, crashes, no recovery |
| Breakpoint | Ramp until an SLO is violated or errors exceed a threshold | until breach | What is the highest load that meets the SLO? (capacity number for planning) | the number you put in the capacity plan |
| Spike | Jump to 5-20x for 30-120 s, then back | minutes | Does it survive and *recover* after a burst? Does autoscaling react in time? | recovery slower than the spike |
| Soak / endurance | Moderate (60-80% of capacity), constant | 4-72 h | What degrades over time? | leaks (memory, fds, connections), compaction, log growth, clock-based bugs, GC creep |

### 10.2 Phases, and what to exclude

1. **Warm-up** (excluded from statistics): populates caches (application, OS page cache, DB buffer pool), establishes connection pools, triggers JIT compilation and lazy initialization. `sdm load --warmup 5s` excludes the first seconds. Production-like warm-up for a database buffer pool can take many minutes: verify it with the hit ratio, not a timer.
2. **Steady state**: the measurement window. Declare it stationary by checking that throughput, latency percentiles and resource usage show no trend: for example compare the first and second halves of the window, and require medians to agree within your noise level (from repeated runs).
3. **Ramp**: increase in steps or linearly (`--rps-profile "0s:100,30s:500,60s:100"`). Step ramps (hold each level for 2-5 min so queues reach equilibrium) give interpretable curves; fast linear ramps measure transient behaviour, not capacity, and can overshoot the knee.
4. **Cool-down / recovery**: return to a low load and measure how long latency takes to come back; the drain time of a backlog is (queue length) / (capacity - lambda).

### 10.3 Experimental rigor

* **One variable at a time.** Change the config or the code or the load. Not two.
* **Repeat.** Run each configuration at least 3-5 times, report the median and the spread (min-max). If run-to-run variation of p99 is 20%, a 10% "improvement" is noise.
* **Control the environment.** Pin the load generator and the system under test to separate CPUs or machines; confirm the generator's CPU is below ~50% of a core per worker; disable frequency scaling or accept the variance and say so; fix `--seed` and the request mix.
* **Realistic workload**: request mix, payload sizes, key distribution (zipf, not uniform; uniform keys understate hot keys, cache hit rates and shard imbalance), connection behaviour (keepalive versus fresh connections), think time. `sdm gen trace` and `sdm gen keys` exist so you do not invent ad-hoc data.
* **Record everything**: git SHA, config, hardware, tool version, seed, time. A result that cannot be reproduced is an anecdote.

### 10.4 Benchmarking pitfalls checklist

| Pitfall | Effect | Defence |
|---|---|---|
| Coordinated omission | Tail latency understated by orders of magnitude | Open loop, intended-time measurement (section 7) |
| Averages only | Hides tail | Histograms, p50/p99/p99.9/max |
| Load generator is the bottleneck | You measure the client | Watch generator CPU, `dropped_client`, use multiple generators |
| Generator on the same host as the SUT | CPU and cache contention, loopback unlike real network | Separate hosts when possible; at minimum separate CPUs, and state the caveat |
| Cold caches or fully-hot caches | Unrepresentative | Warm-up; dataset larger than memory where production is |
| Dataset too small | Fits in CPU cache or buffer pool | Size dataset to production ratios |
| Uniform keys | Hides hot keys and hot partitions | Zipf distribution |
| Ignoring errors | 500s are fast and flatter latency | Report error rate; split latency by status |
| Single run | Cannot separate signal from noise | 3-5 runs, report spread |

---

## 11. Capacity planning and headroom

Capacity planning answers: how many of what do we need, at what cost, so that SLOs hold at the load we expect (and at the load we did not expect)? Allspaw's *The Art of Capacity Planning* (2008) is the classic practitioner text; the method below is a modern, queueing-grounded version.

### 11.1 The procedure

1. **Define the SLO** precisely: SLI (for example "fraction of GET /items requests answered 2xx in under 200 ms, measured at the load balancer"), target (99% over 30 days), error budget.
2. **Model the workload**: request mix, peak-to-average ratio, diurnal shape, growth rate, known step events (launches, sales). For consumer services a peak 2-3 times the daily mean is common (approximate; measure your own). Size for the peak over the *shortest window that matters*, not the 5-minute average.
3. **Measure unit capacity at the SLO** (not at 100% CPU): run a breakpoint test on one instance, and find the highest rate at which p99 (and error rate) meets the SLO. This is **capacity per instance at SLO**, call it X_slo. It is almost always 50-85% of the saturation throughput, and it is the only capacity number that matters.
4. **Compute the fleet**: instances = ceil( peak_rps * (1 + forecast_growth) / (X_slo * efficiency) ) plus redundancy.
5. **Add headroom** (11.2).
6. **Validate** with a fleet-level load test at planned peak with one instance removed; fix surprises (shared bottlenecks such as the database).
7. **Re-forecast on a schedule** (quarterly) and after every launch; capacity is a living document.

### 11.2 Headroom: the four terms

| Term | What it protects against | How to size |
|---|---|---|
| Latency headroom | Staying left of the knee | Operate below X_slo, not at it: with exponential-ish service, mean latency doubles from rho = 0.5 to 0.67 and doubles again to 0.8 |
| Redundancy (N+1, N+2) | Instance or zone loss | With N instances at utilization u, losing one gives u * N / (N - 1): N = 4, u = 0.6 goes to 0.8; N = 10, u = 0.8 goes to 0.89. Small fleets need low utilization. Plan so that u * N / (N - k) <= u_max |
| Deploy headroom | Rolling updates, canaries and restarts remove capacity | Rolling with maxUnavailable 25% means 25% less capacity during deploys; couple deploys to low-traffic periods or surge instead |
| Burst headroom | Poisson fluctuation, spikes, autoscaler lag | Per-second request counts have relative standard deviation 1/sqrt(lambda * 1 s): at 100 req/s it is 10% (3-sigma peaks ~ +30%), at 10 req/s it is 32% (+95%). Spikes beyond this need the autoscaler (11.3) or load shedding |

A worked example (approximate, from the simulation numbers in section 12): service time 20 ms exponential, 8 workers per instance, so saturation throughput is 400 req/s. SLO p99 <= 200 ms. Simulation shows p99 of about 95 ms at 70% utilization, 102 ms at 80%, 112 ms at 85%, 140 ms at 90% and 260 ms at 95%. So **X_slo is about 90-92% = 365 req/s**, a very high number because of pooling across 8 workers. But with a single worker (c = 1) the same SLO is breached at about 54% (the exponential formula: 4.605 * 20 ms / (1 - rho) <= 200 ms). **Same service, same SLO, utilization ceiling of 54% versus 92%, depending on whether the queue is pooled.** This is why you plan from a measured X_slo, not from a CPU rule of thumb.

Then redundancy: N instances at peak. If peak is 2,000 req/s and X_slo = 365 req/s per instance with N+1 and a 15% burst margin: running instances at 85% of X_slo, 310 req/s each. Need ceil(2000 / 310) = 7 instances for the load alone; plus 1 for redundancy = 8. Check: losing one leaves 7 at 286 req/s each, which is 78% of X_slo. Fine. A 2-instance setup would need each to carry the whole load alone.

### 11.3 Autoscaling thresholds

An autoscaler is a **delayed feedback controller**, and delays produce oscillation and overshoot. Model: traffic grows at g (fraction per minute) during a ramp; it takes L minutes from threshold crossing to new capacity serving (metric scrape and evaluation delay, instance provisioning, image pull, process start, warm-up; commonly 1-5 minutes, hardware and platform dependent; measure yours). During that lag load grows by factor (1 + g * L) roughly. To still be below the knee when the new capacity arrives:

**scale-out threshold <= rho_knee / (1 + g * L)**.

Example: knee (SLO-safe utilization) 0.8, growth 10% per minute (a fast ramp), lag 3 minutes: threshold <= 0.8 / 1.3 = **0.62**. If growth is faster than the lag allows (a spike), no threshold works: you need pre-provisioned headroom, queueing with a bound, or load shedding.

Practical rules:

* **Pick the metric that rises before the knee and predicts latency**: concurrency per instance (in_flight / workers, which by Little's law equals rho * c plus queue) or queue depth are good; CPU utilization is acceptable when CPU is the bottleneck; request rate per instance works when capacity per instance is stable. Latency itself is a poor scaling signal because it is nonlinear, noisy and lagging.
* **Scale out fast, scale in slowly** (asymmetric stabilization windows) because the cost of too many instances is dollars and the cost of too few is an outage.
* **Beware scale-in feedback**: removing an instance reduces cache warmth and shifts load, which can push remaining instances over the knee and trigger scale-out again (flapping).
* Kubernetes' Horizontal Pod Autoscaler uses a ratio rule: desiredReplicas = ceil(currentReplicas * currentMetric / targetMetric), evaluated periodically, with stabilization windows; knowing the control law lets you predict its behaviour.

---

## 12. Rust examples

All three programs are std-only, edition 2024, and were compiled with `rustc --edition 2024 -O` and run. Output is approximate (it depends on the seed and the sample count; seeds are fixed here). Note that `gen` is a reserved keyword in edition 2024, so avoid it as an identifier.

### 12.1 A discrete-event M/M/c simulation checked against Erlang C

For FCFS with c identical servers and a single shared queue, there is a compact exact simulation: process arrivals in order; each arrival is served by the server that becomes free earliest; its start time is max(arrival, that server's free time). No event heap is needed.

```rust
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    /// Uniform in (0,1), never exactly 0.
    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn exp(&mut self, rate: f64) -> f64 {
        -self.uniform().ln() / rate
    }
}

/// Erlang C: probability an arrival must wait in M/M/c. `a` = lambda/mu (offered load, Erlangs), requires a < c.
fn erlang_c(c: u32, a: f64) -> f64 {
    let mut b = 1.0; // Erlang B via the stable recurrence
    for k in 1..=c {
        b = a * b / (k as f64 + a * b);
    }
    let rho = a / c as f64;
    b / (1.0 - rho * (1.0 - b))
}

struct Result {
    util: f64,
    mean_wait: f64,
    p99_sojourn: f64,
    p_wait: f64,
}

/// FCFS M/M/c: each arrival takes the server that frees up earliest.
fn simulate(lambda: f64, mu: f64, c: usize, n: usize, seed: u64) -> Result {
    let mut rng = Rng(seed);
    let mut free_at = vec![0.0_f64; c];
    let (mut t, mut busy, mut wait_sum, mut waited) = (0.0, 0.0, 0.0, 0usize);
    let mut sojourn = Vec::with_capacity(n);
    for _ in 0..n {
        t += rng.exp(lambda);
        let (i, &f) = free_at
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        let start = t.max(f);
        let service = rng.exp(mu);
        free_at[i] = start + service;
        wait_sum += start - t;
        if start > t {
            waited += 1;
        }
        busy += service;
        sojourn.push(start - t + service);
    }
    let horizon = free_at.iter().cloned().fold(t, f64::max);
    sojourn.sort_by(f64::total_cmp);
    Result {
        util: busy / (horizon * c as f64),
        mean_wait: wait_sum / n as f64,
        p99_sojourn: sojourn[(n as f64 * 0.99) as usize],
        p_wait: waited as f64 / n as f64,
    }
}

fn main() {
    let mu = 100.0; // 100 req/s per server => 10 ms mean service time
    println!("c rho  | sim Wq(ms) theory Wq(ms) | sim P(wait) theory C | sim p99(ms)");
    for &(c, rho) in &[(1usize, 0.5), (1, 0.8), (1, 0.9), (1, 0.95), (1, 0.99), (4, 0.9), (16, 0.9)] {
        let lambda = rho * mu * c as f64;
        let r = simulate(lambda, mu, c, 2_000_000, 42);
        let ec = erlang_c(c as u32, lambda / mu);
        let wq = ec / (c as f64 * mu - lambda);
        println!(
            "{c:<2} {rho:<4} | {:>9.2} {:>13.2} | {:>10.3} {:>8.3} | {:>8.1}  util={:.3}",
            r.mean_wait * 1e3, wq * 1e3, r.p_wait, ec, r.p99_sojourn * 1e3, r.util
        );
    }
}
```

Expected output (approximate):

```text
c rho  | sim Wq(ms) theory Wq(ms) | sim P(wait) theory C | sim p99(ms)
1  0.5  |      9.97         10.00 |      0.500    0.500 |     91.8  util=0.499
1  0.8  |     39.43         40.00 |      0.799    0.800 |    226.0  util=0.799
1  0.9  |     87.94         90.00 |      0.899    0.900 |    455.2  util=0.899
1  0.95 |    182.28        190.00 |      0.949    0.950 |    912.0  util=0.949
1  0.99 |    912.71        990.00 |      0.989    0.990 |   5378.6  util=0.989
4  0.9  |     19.16         19.69 |      0.785    0.788 |    120.5  util=0.899
16 0.9  |      3.58          3.70 |      0.586    0.591 |     52.6  util=0.899
```

Read the output critically. Simulated mean wait undershoots theory by ~2-8% at high rho: the mean of a heavy-tailed quantity converges slowly, and at rho = 0.99, 2 million arrivals is far too few (the queue's correlation time is about 1/(1 - rho)^2 service times, so there are only ~200 effectively independent samples). That is a general lesson about measuring high-utilization systems: **the closer to the knee, the longer you must run**, and your error bars blow up exactly where you want the answer. The p99 at rho = 0.5 (91.8 ms) matches the exact 4.605 * 10 ms / 0.5 = 92.1 ms.

Exercises: change the service distribution to deterministic and to lognormal and compare with Pollaczek-Khinchine; add a bounded queue and measure the rejection fraction against 1 - 1/rho.

### 12.2 A log-bucket histogram with mergeable counts

A latency recorder must be O(1) to record, constant in memory, accurate in relative (not absolute) terms, and mergeable across hosts. A log-linear layout (the idea behind HdrHistogram and `sdm load`'s report: "log-bucketed, <= 1% error") gives all four. This version keeps 8 significant bits: values below 256 are exact and each power of two above is cut into 128 linear sub-buckets, so the relative error is below 1/128 = 0.78%.

```rust
/// Log-linear histogram: values < 256 are exact; above that each power-of-two range is split
/// into 128 linear sub-buckets, so relative error is < 1/128 (about 0.78%).
const MANT_BITS: u32 = 8;
const EXACT: u64 = 1 << MANT_BITS; // 256
const HALF: u64 = EXACT / 2; // 128

#[derive(Clone)]
struct Histogram {
    counts: Vec<u64>,
    total: u64,
}

fn index_of(v: u64) -> usize {
    if v < EXACT {
        return v as usize;
    }
    let msb = 63 - v.leading_zeros();
    let shift = msb + 1 - MANT_BITS; // >= 1
    let m = v >> shift; // in [128, 256)
    (EXACT + (shift as u64 - 1) * HALF + (m - HALF)) as usize
}

/// Largest value that maps to bucket `i` (what a quantile query reports).
fn upper_of(i: usize) -> u64 {
    let i = i as u64;
    if i < EXACT {
        return i;
    }
    let j = i - EXACT;
    let shift = j / HALF + 1;
    let m = HALF + j % HALF;
    ((m + 1) << shift) - 1
}

impl Histogram {
    fn new() -> Self {
        Histogram { counts: vec![0; index_of(u64::MAX) + 1], total: 0 }
    }
    fn record(&mut self, v: u64) {
        self.counts[index_of(v)] += 1;
        self.total += 1;
    }
    /// Percentiles cannot be averaged; histograms can be added. This is why you ship histograms, not p99s.
    fn merge(&mut self, other: &Histogram) {
        for (a, b) in self.counts.iter_mut().zip(&other.counts) {
            *a += b;
        }
        self.total += other.total;
    }
    fn quantile(&self, q: f64) -> u64 {
        let rank = ((q * self.total as f64).ceil() as u64).max(1);
        let mut seen = 0;
        for (i, &c) in self.counts.iter().enumerate() {
            seen += c;
            if seen >= rank {
                return upper_of(i);
            }
        }
        0
    }
}

fn main() {
    let mut a = Histogram::new();
    let mut b = Histogram::new();
    // Latencies in microseconds: 990k fast requests around 5 ms, 10k slow ones around 800 ms.
    for i in 0..990_000u64 {
        a.record(4_000 + (i * 7919) % 2_000);
    }
    for i in 0..10_000u64 {
        b.record(750_000 + (i * 104_729) % 100_000);
    }
    a.merge(&b);
    for q in [0.5, 0.99, 0.995, 0.999] {
        println!("p{:<5} = {:>7} us", q * 100.0, a.quantile(q));
    }
    // Self-check of the error bound.
    for v in [1u64, 255, 256, 1_000, 123_456, 9_999_999, 1 << 40] {
        let u = upper_of(index_of(v));
        assert!(u >= v && (u - v) as f64 <= v as f64 / 128.0, "v={v} u={u}");
    }
    println!("buckets: {}", a.counts.len());
}
```

Output (approximate; microseconds):

```text
p50    =    5023 us
p99    =    6015 us
p99.5  =  802815 us
p99.9  =  843775 us
buckets: 7424
```

Look at the data: 1% of requests are slow, so p99 sits exactly on the boundary (rank 990,000 of 1,000,000 is the last fast sample) and p99.5 jumps to the slow mode. A single "p99 = 6 ms" would have looked fine; 1% of users get 800 ms. This is why you look at p99.9 and the max as well, and why the histogram, not the mean, is the artifact you store.

### 12.3 Coordinated omission, reproduced

```rust
/// One FIFO server, 10 ms per request, frozen from t=5s to t=6s (GC pause, failover, noisy neighbor).
const SERVICE: f64 = 0.010;
const STALL: (f64, f64) = (5.0, 6.0);

fn finish(start: f64) -> f64 {
    // A request that would start inside the stall cannot begin until it ends.
    let s = if start >= STALL.0 && start < STALL.1 { STALL.1 } else { start };
    s + SERVICE
}

fn pct(v: &mut Vec<f64>, q: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    v[((v.len() as f64 * q) as usize).min(v.len() - 1)] * 1e3
}

fn main() {
    // Closed loop, 1 client: next request is sent only after the previous response.
    let (mut t, mut closed) = (0.0, Vec::new());
    while t < 10.0 {
        let done = finish(t);
        closed.push(done - t);
        t = done;
    }
    // Open loop, 50 req/s: requests are scheduled on a clock; latency is measured from the SCHEDULED time.
    let (mut server_free, mut open) = (0.0_f64, Vec::new());
    for k in 0..500 {
        let intended = k as f64 * 0.020;
        let done = finish(intended.max(server_free));
        server_free = done;
        open.push(done - intended);
    }
    println!("closed loop: n={} p50={:.1} p99={:.1} p99.9={:.1} ms", closed.len(), pct(&mut closed.clone(), 0.5), pct(&mut closed.clone(), 0.99), pct(&mut closed, 0.999));
    println!("open loop:   n={} p50={:.1} p99={:.1} p99.9={:.1} ms", open.len(), pct(&mut open.clone(), 0.5), pct(&mut open.clone(), 0.99), pct(&mut open, 0.999));
}
```

Output:

```text
closed loop: n=902 p50=10.0 p99=10.0 p99.9=1000.0 ms
open loop:   n=500 p50=10.0 p99=970.0 p99.9=1010.0 ms
```

One server, one stall, two measurement methods, two completely different stories. Adding closed-loop workers does not fix it: all workers freeze together during the stall, so the omission is just as large.

---

## 13. Failure modes and how they present

| Failure mode | Symptoms | Metrics that show it | Root cause | Mitigation |
|---|---|---|---|---|
| Knee crossed | p99 and p50 rise together, steady throughput | queue depth > 0 sustained; utilization of the bottleneck > 80% | rho -> 1 | add capacity, shed load, reduce service time |
| Tail-only degradation | p50 flat, p99 up | per-instance p99 diverges; GC time; throttling counters | variance, not load: GC, noisy neighbor, CFS throttling, a slow dependency, lock convoy | isolate; fix variance; hedge |
| Congestion collapse | Throughput constant, goodput near zero, latency near client timeout | server-side latency > client timeout; "client closed connection" counts | unbounded queue plus client timeouts plus retries | bounded queue, deadline propagation, LIFO, 503 early |
| Retry storm / metastable | Load stays high after trigger removed | request rate to dependency 3x normal; retries/total; no recovery without manual intervention | retries multiply; every layer retries | retry budgets (for example <= 10% extra), exponential backoff with jitter, one retry layer, circuit breakers |
| Pool exhaustion | Latency plateaus at pool-wait timeout; DB looks idle | pool in_use = max, waiters > 0; DB CPU low | pool too small for L = lambda * hold time, or connections leaked or held across slow calls | size by Little's law, bound hold time, never hold a connection across an RPC |
| Retrograde scaling | Adding clients or threads lowers throughput | throughput vs concurrency curve bends down | contention/coherency (USL beta) | cap concurrency, shard the contended resource |

The drain-time row is worth quantifying. A stall of duration T at arrival rate lambda builds a backlog of lambda * T requests. Drain takes (lambda * T) / (c*mu - lambda) = T * rho / (1 - rho). At rho = 0.5 a 10 s stall clears in 10 s; at rho = 0.9 it takes **90 s**; at 0.95, **190 s**. Headroom is not just about the steady state; it is also your recovery speed after every incident.

---

## 14. Using the lab tooling (what the labs will ask of you)

* `sdm sim queue`: verify every formula in sections 3 and 4 before trusting it. Discrepancies at rho > 0.95 are expected from slow convergence (12.1); lengthen `--duration`.
* `sdm backend`: configure at runtime with `POST /__admin/config`. With `max_concurrent = c`, `queue_len = Q` and mean service time S it is an M/G/c/(c+Q) system with capacity c / S. `latency_ms` sleeps (virtual servers, no CPU); `cpu_ms` burns real CPU, so the host's core count joins the model. Read `GET /__admin/stats` for `in_flight`, `queue_depth`, `rejected`.
* `sdm load http`: open-loop. Use `--rps-profile` for ramps, `--warmup` for exclusions, `--report json --out FILE` plus `sdm util tail-lat --window 1s` for per-second percentiles. **Validity checks for every run**: `dropped_client` = 0, achieved_rps close to target, generator CPU low.
* Closed-loop clients are deliberately not in `sdm load`: for the coordinated omission lab you write a 15-line closed loop in any language (N workers: send, wait, record own latency) and feed the file to `sdm util histogram`.
* Fan-out experiment: several `sdm backend` instances with a heavy-tailed `latency_ms`, a small aggregator (any language) that calls n of them in parallel and waits for all; compare the aggregate p50/p99 for n = 1, 10, 100 with 1 - (1 - p)^n.
* `observability.yml` to chart RED metrics during a ramp.

---

## 15. Day-by-day plan (7-8 days, 1.5-3 hours each)

| Day | Focus | Read in this lesson | Do |
|---|---|---|---|
| 1 | Little's law and operational laws | 1-3 | `labs.md`: the Little's law labs with `sdm sim queue` (verify L = lambda W on three configurations) and the in-flight-from-counters exercise; `drills.md`: Little's law drills |
| 2 | Utilization, hockey stick, M/M/1, M/M/c, Erlang C | 4 | `labs.md`: sweep rho from 0.3 to 0.98 in `sdm sim queue` and compare with the table in 4.1; pooling versus separate queues; service-time variability (const vs exp vs lognormal). Reproduce the Rust simulation (12.1) from memory |
| 3 | Real server: find the knee | 4.4, 10, 14 | `labs.md`: `sdm backend` with `max_concurrent`, `queue_len`; ramp with `sdm load`, locate the knee, observe 503 rejection and goodput; predict first from capacity = c / S |
| 4 | Percentiles, histograms, coordinated omission | 5.1, 6, 7, 12.2, 12.3 | `labs.md`: closed-loop versus open-loop under an injected stall; histogram merge exercise; `drills.md`: percentile aggregation drills |
| 5 | Tail at scale and fan-out | 5.2 | `labs.md`: fan-out experiment against the formula, then hedged requests; `drills.md`: fan-out estimation drills |
| 6 | Load test design, scaling laws, saturation | 8, 9, 10 | `labs.md`: step ramp, spike and recovery drain-time measurement, a short soak; fit USL to a concurrency sweep with `cpu_ms` set. `drills.md`: USE-method triage drills |
| 7 | Capacity planning and autoscaling | 11 | Start `project.md`: pick the service, define SLOs, run the baseline and breakpoint tests on a single instance |
| 8 | Project completion and self-check | 13 | Finish `project.md` (fleet-level validation, autoscaling threshold, report and design doc); complete `review.md` and do the interview prompts aloud, with a timer |

If you have only 5 days: merge days 1-2, merge 4-5, and do the project on days 4-5 in condensed form (single-instance breakpoint plus the written plan).

---

## 16. Anti-patterns and interview traps

* **"We'll run at 90% utilization to save money."** Without computing the latency at that utilization for the real service-time distribution. Ask: at what rho does p99 hit the SLO, and what happens to rho when one node dies?
* **"Our p99 is 100 ms so we are fine"** for a fan-out-100 composed request. Compute the composed tail.
* **Testing with a closed-loop harness and quoting percentiles.** Say "coordinated omission" and name the fix (open-loop schedule, latency from intended time).
* **Increasing timeouts or queue length to fix overload.** It converts errors into latency and then into collapse. Prefer shorter timeouts, bounded queues and shedding.
* **Retrying at every layer without budgets.**
* **Scaling the stateless tier in front of a fixed-size bottleneck.**
* **Interview trap:** "How many servers do I need for 10k req/s?" The staff-level answer asks for the SLO, the latency distribution, the service demand per request at each resource, the peak-to-average ratio, failure domains, and then computes from X_slo, not from "one server does 1k req/s".
* **Interview trap:** claiming "M/M/1 says..." about a real system without stating the assumptions (Poisson arrivals, exponential service, infinite buffer, independence). Real traffic is burstier and real service times heavier-tailed, so M/M/1 is usually *optimistic*. The correct use of the model is to get shapes and ratios, then verify by measurement.

---

## 17. Further reading

* Harchol-Balter, *Performance Modeling and Design of Computer Systems: Queueing Theory in Action* (Cambridge, 2013). The best modern, example-driven treatment (M/M/1 through M/G/1, scheduling, open versus closed).
* Gunther, *Guerrilla Capacity Planning* (Springer, 2007): the USL and practical capacity modelling.
* Nichols and Jacobson, "Controlling Queue Delay", ACM Queue, 2012. Maurer, "Fail at Scale", ACM Queue, 2015.
* Kleinrock, *Queueing Systems, Volume 1: Theory* (Wiley, 1975). The classical reference.
* Allspaw, *The Art of Capacity Planning* (O'Reilly, 2008; 2nd ed. by Arun Kejariwal and Allspaw, 2017).
* Gregg, *Systems Performance: Enterprise and the Cloud* (2nd ed., Addison-Wesley, 2020): the USE method and observability tools.
* Beyer, Jones, Petoff, Murphy (eds.), *Site Reliability Engineering* (O'Reilly, 2016): chapters on monitoring (four golden signals), handling overload, addressing cascading failures.
* Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapter 1 on describing load and performance (percentiles, tail latency amplification).
* Little, "A Proof for the Queuing Formula: L = lambda W", Operations Research 9(3), 1961.
* Denning and Buzen, "The Operational Analysis of Queueing Network Models", ACM Computing Surveys, 1978.
* Dean and Barroso, "The Tail at Scale", Communications of the ACM, 2013.
* Schroeder, Wierman, Harchol-Balter, "Open Versus Closed: A Cautionary Tale", NSDI 2006.
* Amdahl, "Validity of the single processor approach to achieving large scale computing capabilities", AFIPS 1967.
* Bronson et al., "Metastable Failures in Distributed Systems", HotOS 2021.
* Mytkowicz, Diwan, Hauswirth, Sweeney, "Producing Wrong Data Without Doing Anything Obviously Wrong!", ASPLOS 2009.
* Gil Tene's talk "How NOT to Measure Latency" and the HdrHistogram project documentation (coordinated omission, histogram design).
* The Amazon Builders' Library articles "Timeouts, retries, and backoff with jitter" and "Using load shedding to avoid overload".
