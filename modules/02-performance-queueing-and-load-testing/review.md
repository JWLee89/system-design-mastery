# Module 02 review: self-check questions and interview prompts

Part A has 22 self-check questions. Answer each in writing before opening the details; a question is "passed" only if your answer contains the key numbers or the named mechanism, not just the gist. Part B has four interview-style prompts to do aloud with a timer, with a scoring rubric.

---

## Part A: self-check questions

### A1. Little's law

**Q1.** State Little's law, its conditions, and why it holds for any arrival process, service distribution and scheduling discipline. Give one situation where applying it gives a misleading answer.

<details><summary>Answer</summary>

L = lambda * W: the long-run average number of items in a system equals the long-run average arrival rate times the average time an item spends in it. Conditions: the system is stable (long-run departures equal arrivals, so no unbounded growth) and L, lambda and W are measured at the same boundary over the same interval. It needs no distributional assumption because it is an accounting identity of areas under the occupancy curve. It misleads in transient or overloaded intervals: during a ramp or when lambda exceeds capacity, L grows without bound and applying L = lambda W over a short window mixes non-stationary quantities. Use steady-state windows.

</details>

**Q2.** A service has 2,000 req/s and holds a DB connection for 8 ms per request; the pool has 20 connections. What is the pool utilization, and is a pool of 20 safe?

<details><summary>Answer</summary>

L = 2,000 * 0.008 = 16 connections busy, utilization 80%. At 80% a pool of 20 (M/M/20, a = 16) has Erlang C about 0.26 and mean wait about 0.5 ms, small in absolute terms but it grows steeply: at 90% (a = 18) P(wait) rises to about 0.55 for a 12 ms hold. A pool of 20 is a latent bottleneck: it works on average and fails on bursts (per-second counts at 2,000 req/s have 2.2% relative standard deviation, but traffic is usually burstier than Poisson). Size for the peak and keep utilization well below 80%, or bound hold time.

</details>

**Q3.** What do the utilization law, the forced-flow law and service demand say, and how do you find the bottleneck from them?

<details><summary>Answer</summary>

Utilization law U = X * S: busy fraction equals throughput times service time. Forced-flow: if each request visits a resource V times, X_resource = V * X. Service demand D = V * S is the total service time per request at that resource; the bottleneck is the resource with the largest D and system throughput is bounded by 1 / D_max. Example: five 3 ms queries per request means D_db = 15 ms, so at most 66.7 req/s through that single database regardless of how many app servers there are.

</details>

**Q4.** Define the saturation population N* in a closed system and say what happens above it.

<details><summary>Answer</summary>

N* = (D + Z) / D_max, where D is total demand, Z think time, D_max the bottleneck demand. Below N* throughput grows about linearly with users; above N* throughput is pinned at 1 / D_max and response time grows by about D_max per added user (R = N * D_max - Z). With D = 24 ms, D_max = 15 ms, Z = 2 s: N* = 135.

</details>

### A2. Utilization, variability and pooling

**Q5.** For M/M/1, what is the mean sojourn time and the p99 as a multiple of the service time at utilization 0.5 and 0.9?

<details><summary>Answer</summary>

Mean W = E[S] / (1 - rho): 2x at rho 0.5, 10x at 0.9. The sojourn time is exponential with rate mu - lambda, so p99 = 4.605 * E[S] / (1 - rho): 9.2x at 0.5 and 46x at 0.9. Going from 50% to 90% utilization multiplies latency by 5; from 90% to 99% by another 10.

</details>

**Q6.** The SLO is p99 <= 10 service times on a single exponential server. What is the highest sensible utilization? How does it change with 8 pooled servers?

<details><summary>Answer</summary>

Single server: 4.605 / (1 - rho) <= 10 gives rho <= 0.54. With 8 servers sharing one queue the p99 floor is 4.6 service times (the service distribution itself) and queueing adds little until very high utilization; the exact M/M/8 p99 reaches 10 service times near rho = 0.94 (computed with Erlang C). The same SLO allows 54% versus about 94% depending on pooling. Plan from a measured X_slo, not a fixed CPU rule.

</details>

**Q7.** Compare mean waiting for deterministic, exponential and heavy-tailed (lognormal, c_s^2 = 8.5) service at the same utilization.

<details><summary>Answer</summary>

Pollaczek-Khinchine: Wq = rho / (1 - rho) * (1 + c_s^2) / 2 * E[S]. Relative to M/M/1 (c_s^2 = 1): deterministic is 0.5x, lognormal sigma 1.5 (c_s^2 = e^2.25 - 1 = 8.5) is (1 + 8.5) / 2 = 4.75x. Heavy-tailed service causes head-of-line blocking; separate pools for fast and slow classes, timeouts, and shortest-job-first approximations help.

</details>

**Q8.** State Kingman's approximation and the three levers it implies.

<details><summary>Answer</summary>

E[Wq] ~ rho / (1 - rho) * (c_a^2 + c_s^2) / 2 * E[S]. Levers: lower rho (add capacity), lower c_s^2 (stabilize service times), lower c_a^2 (smooth arrivals: queue in front, rate limiting, jitter on timers and retries). It is a heavy-traffic approximation, best near rho = 1.

</details>

**Q9.** Four workers share one queue versus four workers each with their own queue (random assignment) at rho = 0.9 and 10 ms service. Give the mean waits and the reason.

<details><summary>Answer</summary>

Shared queue (M/M/4): mean wait about 19.7 ms (Erlang C 0.788). Four separate queues: each is an M/M/1 at 0.9, mean wait 90 ms (4.6x worse). In the separate design a request can wait behind a long job while another worker idles; pooling removes that. Practical consequences: single shared connection pool or thread pool, work stealing, least-connections or power-of-two-choices balancing rather than random.

</details>

### A3. Queue discipline and overload

**Q10.** A server with capacity 400 req/s and a bounded queue is offered 600 req/s. What happens to throughput, rejection and latency of accepted requests?

<details><summary>Answer</summary>

Throughput saturates at about 400 req/s (goodput 400); about 1 - 400/600 = 33% of requests are rejected (503); latency of accepted requests is bounded by about queue_len * S / c plus service time. Overload becomes errors, not unbounded latency.

</details>

**Q11.** Why does an unbounded queue with client timeouts produce congestion collapse, and how long does it take at 20% overload with a 1 s timeout and 1,000 req/s capacity?

<details><summary>Answer</summary>

The backlog grows at (lambda - capacity), so waiting time grows linearly. Once waiting time exceeds the client timeout, every request the server finishes has already been abandoned: throughput stays at capacity while goodput is about 0 (useful work done is zero). Time to collapse = timeout * capacity / (lambda - capacity) = 1 * 1,000 / 200 = 5 s. Mitigations: bounded queue (reject fast), deadline propagation and cancellation, LIFO or stale-drop, retry budgets, shed at the edge.

</details>

**Q12.** After a 10 s stall at lambda = 90% of capacity, how long until the backlog drains? At 50%?

<details><summary>Answer</summary>

Drain time = T * rho / (1 - rho): at 0.9 it is 10 * 9 = 90 s; at 0.5 it is 10 s. Backlog lambda * T drains at (capacity - lambda). Utilization sets not only latency but also recovery speed after every incident.

</details>

### A4. Percentiles, tails, fan-out

**Q13.** Why must you not average percentiles across hosts? What do you do instead?

<details><summary>Answer</summary>

Percentiles are not linear: the p99 of a union is not a function of the members' p99s (it depends on the whole distributions and on traffic weights). Host A 9,000 req/s with p99 20 ms and host B 1,000 req/s with p99 500 ms: the fleet p99 can be anywhere in about [20, 500] ms. Ship mergeable histograms (log-linear buckets, add counts) and compute quantiles from the merged histogram.

</details>

**Q14.** A request fans out to 100 shards each with p99 = 100 ms. What fraction of requests wait at least 100 ms, and what per-shard quantile is needed for the composed request to be fast 99% of the time?

<details><summary>Answer</summary>

1 - 0.99^100 = 63.4% wait at least one slow shard. For a 99% composed target each call needs 0.99^(1/100) = 0.9999, the per-shard p99.99. Rule: fan-out n costs about log10(n) nines. The formula assumes independence; correlated slowness changes it (usually fewer but system-wide slow requests).

</details>

**Q15.** Describe hedged requests, their cost and their failure mode.

<details><summary>Answer</summary>

Send a duplicate request to another replica if no response arrives after about the single-call p95, take the first answer and cancel the other. Extra load is about 5% (the fraction slower than p95) and can cut the per-call tail dramatically (for a lognormal call with p99 about 6x mean, from 1% beyond the old p99 to a few hundredths of a percent). Requirements: idempotent reads, cancellation. Failure mode: when the system is near saturation, extra load raises latency, more calls exceed the hedge delay, and load rises further (positive feedback); use a hedge budget.

</details>

**Q16.** Why does a 1-minute window at 50 req/s not support a p99.9 SLO?

<details><summary>Answer</summary>

It has 3,000 samples, so p99.9 is determined by 3 samples (relative error about 1 / sqrt(3), over 50%). To resolve p99.9 with about 10% tail-count error you need roughly 100,000 samples (about 6.7 minutes at 250 req/s); compute SLO compliance over longer windows or from merged histograms.

</details>

### A5. Load testing

**Q17.** Define coordinated omission and the two-part fix. What does `dropped_client` mean?

<details><summary>Answer</summary>

When a load generator waits for each response before sending the next request, a server stall suppresses exactly the requests that would have been sent (and delayed) during the stall; the generator coordinates with the system under test and understates tail latency (example: closed-loop p99 5 ms versus open-loop p99 1.9 s for the same 2 s stall). Fix: (1) schedule requests on a clock independent of responses (open loop), and (2) measure latency from the intended send time. `dropped_client` counts scheduled requests the generator could not send because the `--concurrency` cap was hit; a nonzero value means the generator (not the server) is the limiting factor and the run is invalid for that rate.

</details>

**Q18.** When is a closed-loop workload model correct, and when open?

<details><summary>Answer</summary>

Closed: a fixed population that waits for responses, such as a batch with a fixed worker pool or a bounded set of internal clients; offered load self-throttles when the server slows. Open: independent arrivals (public internet traffic); offered load is unchanged when the server slows, queues grow. Most web workloads are partly open (open session arrivals, closed within a session). When uncertain, use open: it fails safe by revealing queueing instead of hiding it.

</details>

**Q19.** List five benchmarking pitfalls and the defence for each.

<details><summary>Answer</summary>

Coordinated omission (open loop, intended-time latency); reporting means only (histograms, p50/p99/p99.9/max); generator is the bottleneck (watch generator CPU and `dropped_client`, use multiple generators); cold or fully hot caches and datasets that fit in memory (warm-up verified by hit ratio, production-sized data); uniform keys instead of skewed (zipf); ignoring errors, since fast 500s flatter latency (report error rate and latency by status); single runs (3-5 repeats, median and spread); loopback on the same host (state the caveat or separate hosts).

</details>

### A6. Scaling and saturation

**Q20.** With p = 0.95 parallelizable, what are Amdahl speedups at 8, 64 and infinite workers? What does the USL add?

<details><summary>Answer</summary>

S(8) = 5.9, S(64) = 15.4, limit 20. The USL, C(N) = N / (1 + alpha (N - 1) + beta N (N - 1)), adds the coherency term beta (crosstalk quadratic in N) so throughput peaks at N* = sqrt((1 - alpha) / beta) and then declines (retrograde scaling). Example alpha 0.05, beta 0.001: peak at N* = 30.8 with C about 9.0, and C(64) = 7.8. Fit alpha and beta from at least six distinct N values, then test the prediction at another N.

</details>

**Q21.** Explain USE and RED, and why container CPU limits can make average CPU lie.

<details><summary>Answer</summary>

USE (for resources): utilization, saturation, errors, including software resources (pools, locks, file descriptors). RED (for services): rate, errors, duration. Golden signals: latency, traffic, errors, saturation. With a CFS quota of 100 ms per 100 ms period and 4 busy threads, the quota is gone after 25 ms and the cgroup is paused for 75 ms: tail latency shows 75 ms stalls while average CPU shows 25-40%. Check `nr_throttled` and `throttled_usec` in `cpu.stat`. Saturation is the early warning; utilization is a lagging time average.

</details>

### A7. Capacity planning and autoscaling

**Q22.** How do you compute a fleet size, and what is the autoscaling threshold formula? Include an example.

<details><summary>Answer</summary>

Measure X_slo (highest per-instance rate meeting p99 and error SLOs) with a breakpoint test. Fleet = ceil(peak * (1 + growth) / (X_slo * fraction)) plus redundancy, then validate at peak with one instance removed. Example: peak 6,000 req/s, growth 30%, X_slo 240, run at 85% of X_slo: ceil(7,800 / 204) = 39, plus 1 = 40. Headroom terms: latency (stay left of the knee), redundancy (u * N / (N - k)), deploy, burst (relative standard deviation 1 / sqrt(lambda * window)). Autoscaling threshold <= rho_knee / (1 + g * L): knee 0.75, growth 8% per minute, lag 4 minutes gives 0.57. Scale out fast, in slowly; scale on in-flight per instance or queue depth, not on latency.

</details>

---

## Part B: interview-style prompts

Run each prompt with a 25-minute timer, talking aloud with a whiteboard (or paper). Record yourself and score against the rubric. Each prompt lists the points a strong answer covers.

### Prompt 1: "How many servers do I need for 10,000 requests per second?"

<details><summary>What a strong answer covers</summary>

* Does not answer with a number first. Asks for: the SLO (percentile and threshold), the latency distribution and service demand per request at each resource, peak-to-average ratio and growth, failure-domain requirements, the request mix (heavy classes), whether the 10k is average or peak.
* Computes from a measured X_slo per instance, not 100% CPU: explains that X_slo is typically 50-85% of saturation, depends on c_s^2 and pooling, and must be measured by a breakpoint test with open-loop load.
* Does the arithmetic out loud: for example S = 20 ms, 8 workers, saturation 400 req/s, X_slo 350, run at 85% -> 300 req/s per instance; peak 10,000 * 1.2 growth = 12,000 / 300 = 40, +1 = 41; checks utilization after one loss (12,000 / 40 = 300, fine).
* Names the shared bottlenecks (database, cache, downstream) and says the stateless tier's capacity is irrelevant if D_max is elsewhere.
* States validation: fleet test at peak with one instance removed, then autoscaling and rolling-deploy headroom.
* Flags assumptions and what would change the answer by 3x.

</details>

### Prompt 2: "Our load test says p99 = 12 ms. Production users report 2-second timeouts. What happened and how do you find out?"

<details><summary>What a strong answer covers</summary>

* Hypothesis 1: coordinated omission. A closed-loop harness (N threads, wait for response) stalls with the server and omits the delayed requests: one slow sample per thread during a 2 s stall. Fix with an open-loop generator and latency from intended send time; check `dropped_client`-style counters.
* Hypothesis 2: the test does not reproduce production: warm caches, small dataset, uniform keys, keepalive connections only, loopback, different request mix, no failures. Hypothesis 3: percentile aggregation across instances or windows (averaged p99s), too-short windows for the quantile, successes only.
* The method: reproduce the stall (GC pause, failover, noisy neighbour) in a test with the proxy or the backend; compare closed- and open-loop numbers on the same server (expect a gap of 100x in p99 for a stall of 2 s); examine production per-second tail latency and queue depth; check timeouts and retries (retry amplification), CFS throttling, pool exhaustion.
* Quantifies: the 2 s stall at 50 req/s means 100 delayed requests plus a drain tail; drain time T * rho / (1 - rho).
* Fixes: open-loop testing in CI, histogram-based metrics, SLOs on tail latency, load shedding and deadlines.

</details>

### Prompt 3: "Design the autoscaling policy for a service whose capacity per instance is 300 req/s at SLO, new instances need about 3 minutes to serve traffic, and traffic can climb 10% per minute at peak."

<details><summary>What a strong answer covers</summary>

* Treats the autoscaler as a delayed feedback controller: lag L = 3 min, growth g = 10% per min, knee utilization from measurement (say 0.8 in terms of X_slo): threshold <= 0.8 / (1 + 0.1 * 3) = 0.615, so about 60%.
* Chooses the metric: in-flight (concurrency) per instance or queue depth, because by Little's law in-flight = rho * c, it leads latency and is linear; CPU only if CPU is the bottleneck; not latency (nonlinear, noisy, lagging).
* Scale out fast (short evaluation window, large step or proportional step using ratio rule), scale in slowly (stabilization window, one at a time) with reasoning about flapping and cache warmth.
* Addresses what the threshold cannot fix: a spike faster than the lag (pre-provisioned headroom, scheduled scaling for known events, bounded queues and load shedding, warm pools to cut L); N+1 and deploy headroom as a floor; min and max replicas; the shared bottleneck behind the fleet.
* Validation plan: ramp test with a scaler harness measuring SLO-violating seconds for the chosen threshold and for a worse one; failure of the scaler itself.

</details>

### Prompt 4: "Our search page fans out to 100 shards. Each shard has p99 = 100 ms, but the page p50 is 100 ms. Why, and what do you do?"

<details><summary>What a strong answer covers</summary>

* Arithmetic: 1 - 0.99^100 = 63% of requests wait for at least one slow shard, so the page p50 is about the shard p99 (the median of the max of 100 draws).
* Caveats: independence assumption; correlated slowness; the composed latency is the maximum of n draws and should be measured empirically from recorded samples.
* Mitigations in order: reduce fan-out (partitioning, caching, tiered index), reduce variability (isolate batch work, GC tuning, CPU limits and throttling, hot partitions), hedged requests after about p95 (cost about 5% extra load, needs idempotence and cancellation, caution near saturation), tied requests, backup requests with a budget, tighter shard SLOs (p99.99 for 99% composed).
* Measures: per-shard latency histograms merged correctly, per-request fraction slow, correlation between shards, extra load from hedges, and checks that the hedge does not trigger a metastable overload.
* Mentions graceful degradation: return partial results after a deadline.

</details>

### Scoring rubric (use for each prompt)

Score each dimension 0-4; total out of 24.

| Dimension | 0-1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Framing and clarifying questions | Starts computing or designing at once; no SLO | Asks one or two generic questions | Asks for SLO percentile and threshold, workload shape, failure requirements | Also states assumptions explicitly, identifies which assumption would change the design by 3x |
| Quantitative reasoning | No numbers, or wrong formulas | Right formulas, arithmetic errors, no units | Correct arithmetic with units (Little's law, M/M/c or 1/(1 - rho), fan-out, drain time) and sanity checks | Plus: sensitivity analysis, error bars, notes where M/M/1 is optimistic and why |
| Measurement and validity | Relies on averages or a single run | Mentions load testing generically | Open loop, percentiles from histograms, warm-up, repeats, validity checks, steady-state window | Plus: names coordinated omission mechanism, generator bottleneck, sample-size limits for the tail, and a falsifiable hypothesis |
| Failure modes | Only the happy path | Mentions overload or failure of one component | Covers overload behaviour (bounded queues, shedding), instance loss (N+1), retries and metastability, slow dependency | Plus: recovery time (drain), blast radius, scaler failure, and a detection metric for each |
| Trade-offs and recommendation | No decision | A decision with one sentence of reasoning | Compares options with costs and risks, decides, says when to revisit | Plus: quantifies cost of each option and the condition under which the decision flips |
| Communication | Rambling, unstructured | Understandable but out of order | Structured (clarify, estimate, design, validate, risks), uses diagrams | Concise, anticipates follow-ups, finishes within time with a summary |

Interpretation of the total (out of 24): 20-24 staff-level; 16-19 senior (solid, missing depth in one or two dimensions); 11-15 mid-level (mechanisms known, quantitative discipline or failure analysis missing); below 11 repeat the module drills and labs 4-6 before retrying.
