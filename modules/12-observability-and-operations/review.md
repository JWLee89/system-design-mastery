# Module 12 review: Observability and operations

Twenty-two self-check questions with answers, then four interview prompts with a scoring rubric. Answer each question aloud or in writing *before* opening the answer; a one-line answer that names the mechanism and one number is the target. Section references are to `README.md`.

---

## Part 1: Self-check questions

**Q1.** What is the practical difference between monitoring and observability, and why does dimensionality matter?

<details><summary>Answer</summary>

Monitoring answers predefined questions (is p99 above 300 ms? is the disk full?) and covers known-unknowns. Observability is the ability to answer *new* questions about internal state from external outputs without shipping new code, which is what unknown-unknowns need. The enabler is dimensionality: pre-aggregated metrics can be sliced only by the few low-cardinality labels chosen in advance (each label combination is a stored series), while wide events and traces keep per-request detail with high-cardinality fields (tenant, build sha, user), so you can group and filter after the fact. Mature systems use both: metrics for cheap always-on alerting, events and traces for exploration (section 2.1).
</details>

**Q2.** Why does Prometheus expose counters and compute rates in the query instead of exposing a "requests per second" gauge? What goes wrong with averaging a ratio across instances?

<details><summary>Answer</summary>

A counter survives missed scrapes (the next scrape still carries the total, so `rate()` stays right), tolerates restarts (resets are detected), and lets you choose the window at query time. A rate gauge loses information on every missed scrape and cannot be re-windowed. Ratios must be a *ratio of sums*: an instance at 1 req/s with 50% errors and one at 1,000 req/s with 0% average to "25%" but the truth is `0.5/1001`, about 0.05%. Store the numerator and denominator, aggregate both, then divide (section 3.1).
</details>

**Q3.** You have per-replica p99 latencies. Why can you not compute the fleet p99 from them, and what do you export instead?

<details><summary>Answer</summary>

A percentile is a property of the whole distribution and is not additive; it depends on group sizes and shapes. Example (section 3.5): 98,000 requests at 10-29 ms and 2,000 at 900-1,099 ms give p99s of 29 ms and 1.1 s whose mean is 568 ms, a number describing no request, while the true p99 is about 1 s. Export a histogram with identical bucket boundaries (or a mergeable sketch): bucket counts add across replicas and time, and the quantile is computed after the sum (`histogram_quantile(0.99, sum by (le) (rate(..._bucket[5m])))`). Summaries cannot be merged.
</details>

**Q4.** All your requests take 260 ms and your buckets are ..., 0.1, 0.25, 0.5, ... What does `histogram_quantile(0.99)` return, and what rule prevents this?

<details><summary>Answer</summary>

All observations fall in (0.25, 0.5]; the estimator assumes a uniform spread inside the bucket, so it returns `0.25 + 0.99 x 0.25 = 0.4975 s`, a 91% overestimate (lab 2 reproduced the same effect with buckets 0.2 and 0.3: 0.299 s against 0.26 s). Beyond the top finite bucket the estimate is capped at that bucket's bound. Rules: put a bucket boundary exactly at every SLO threshold (then "fraction under the threshold" is exact), use roughly geometric spacing (factor 1.5-2.5), cover from the smallest plausible latency to above the timeout, 10-16 buckets.
</details>

**Q5.** A developer adds `user_id` to a request histogram with 12 finite buckets. 100,000 active users, 1 route, 1 status class. How many series, how much memory, and what are the guard rails?

<details><summary>Answer</summary>

Series per label set `12 + 1 (+Inf) + 2 (_sum, _count) = 15`; `100,000 x 15 = 1,500,000` series, about 4.5-12 GB at 3-8 KB per series, and scrape size of tens of MB. Guard rails: labels must have bounded small domains known at design time; never use user, session, request id, IP, trace id or free text as labels (use logs, events, traces); pre-register series; `sample_limit` and `label_limit` per scrape job so the offender fails its scrape (`up == 0`) instead of poisoning the server; review the TSDB status page; a CI check for series per instance (lab 7).
</details>

**Q6.** Consequences of Prometheus being pull-based: name three benefits and two limitations.

<details><summary>Answer</summary>

Benefits: `up` is a free liveness signal for every target (a down service is `up == 0`, no heartbeat needed); the server controls the scrape rate and can reject a bad target; targets need no knowledge of the monitoring system and you can `curl` the same page the server sees. Limitations: short-lived jobs may finish between scrapes (use a push gateway or write at exit), resolution is the scrape interval (a 3 s spike is invisible in a gauge at 15 s, though counters and histograms still account for it), and the server must reach targets (network paths, NAT). Also: a single Prometheus is not horizontally scalable or highly available on its own (section 4.1).
</details>

**Q7.** Why should a `rate()` window be at least four scrape intervals? What is `irate` good for?

<details><summary>Answer</summary>

`rate` needs at least two samples in the window, and with a 15 s scrape a 30 s window can hold only 2, so one missed or late scrape produces a gap or a wrong value; four intervals tolerates a miss (lab 1: a window shorter than the scrape interval returns an empty result). Longer windows smooth and lag; shorter react and flap. `irate` uses the last two samples: good for zooming in on a spike on a graph, bad for alerts because it is noisy. `rate`'s extrapolation also makes `increase()` non-integer, so do not use it for exact accounting.
</details>

**Q8.** Contrast RED, USE and the four golden signals. Which do you use for a user-facing API and which for a database connection pool?

<details><summary>Answer</summary>

RED (rate, errors, duration) describes request-driven services from the caller's side; USE (utilization, saturation, errors) describes resources (CPU, disk, pool, queue); the golden signals (latency, traffic, errors, saturation) are RED plus saturation. For the API: RED at the edge, with latency of successes and failures measured separately (a fast 500 pulls latency down while the user suffers). For a pool: USE, with the real signal being *wait time for a connection* (saturation), not "in use / max". RED says what the symptom is; USE says which resource is the cause.
</details>

**Q9.** Define SLI, SLO, SLA and error budget. Compute the budget for 99.9% and 99.99% over 30 days.

<details><summary>Answer</summary>

SLI: a measured ratio of good events to valid events from the user's perspective. SLO: a target for the SLI over a window ("99.9% of valid requests are good over a rolling 30 days"). SLA: a contract with consequences, looser than the SLO. Error budget: `1 - SLO`, the unreliability you may spend on launches and failures. Over 43,200 minutes: 99.9% gives 43.2 minutes of full outage; 99.99% gives 4.32 minutes (too short for any human response, so it requires automation). The budget is only useful with an error-budget policy agreed in advance with product: ship while budget remains, prioritize reliability when it is exhausted or burning fast.
</details>

**Q10.** Explain multi-window multi-burn-rate alerting. Why two windows, why is the short window about 1/12 of the long, and what are the three standard rules?

<details><summary>Answer</summary>

Burn rate is `error ratio / (1 - SLO)`; the alert fires only if *both* a long and a short window exceed the threshold. The long window ensures significance (real budget is already spent, so blips do not page); the short window ensures the alert is *still true* and so resets within minutes of recovery. Without it an outage that ended 20 minutes ago keeps paging (lab 4: with a 5% outage lasting 30 minutes, the alert resolved at about 94 min with the short window and about 133 min without, 43 minutes after recovery). Short about 1/12 of long balances reset time against noise. Standard rules for a 30-day SLO: 14.4x over 1 h and 5 m (2% of budget, page), 6x over 6 h and 30 m (5%, page), 1x over 3 d and 6 h (10%, ticket).
</details>

**Q11.** At SLO 99.9%, a 3% error ratio starts now. When does the 14.4x/1 h rule page, and how much budget is gone by then? What if the ratio is 0.8%?

<details><summary>Answer</summary>

Burn is 30. The 1-hour average reaches the threshold at `14.4/30 x 60 = 28.8 min`; budget burned by then `30 x (28.8/60)/720 = 2.0%` (always 2% for this rule). At 0.8% the burn is 8: the fast rule never fires (8 < 14.4); the 6x/6 h rule fires when `0.008 x t/6 h = 0.006`, so `t = 4.5 h`, at which point `8 x 4.5/720 = 5%` of the budget is gone. Anything between burn 1 and 6 becomes a ticket via the 3 d window.
</details>

**Q12.** Why is "alert if CPU > 80% for 5 minutes" a bad page, and when are cause-based alerts justified?

<details><summary>Answer</summary>

It is a cause, not a symptom: it fires with no user impact (self-healing, batch work) and stays silent when users are hurt without high CPU (a dependency timeout, a deadlock, a bad config). Pages must be urgent, actionable, novel and user-visible or imminently so. Cause-based alerts earn their place when they give *lead time* the SLO alert cannot: disk full in under 4 h (`predict_linear`), certificate expiring in 14 days, replication broken, consumer lag that will breach freshness in 40 minutes. Those route as tickets or low-urgency pages unless time-to-impact is short. Also alert on absence (`up == 0`, `absent()`, a Watchdog) because silence is not health.
</details>

**Q13.** A service receives 1 request per minute and has a 99.9% SLO. What happens with the standard burn-rate rules, and what do you do?

<details><summary>Answer</summary>

One failed request in an hour is `1/60 = 1.67%`, a burn of 16.7, above 14.4, and in the 5-minute window it is 20%: **one failure pages** (reproduced with `promtool` in lab 4). The arithmetic breaks because the denominator is tiny. Options: add a traffic floor (`and sum(increase(...[1h])) > 100`), generate steady synthetic traffic (which then tests the whole path but must be excluded from business SLOs or isolated), lengthen windows or downgrade to tickets, alert on error *counts* in addition to ratios. Conversely at very high volume a statistically solid 0.001% error rate is irrelevant; the SLO threshold encodes relevance.
</details>

**Q14.** What is in a `traceparent` header and what must a receiver do when it is missing or malformed? What is the most common tracing bug?

<details><summary>Answer</summary>

`00-<32 hex trace-id>-<16 hex parent-id>-<2 hex flags>`: version, trace id (128-bit), the *caller's span id* as parent id, and flags (bit 0 = sampled, a recommendation downstream should honor). Lowercase hex only; version `ff` and all-zero ids are invalid; version `00` is exactly 55 bytes. A receiver that cannot parse the header starts a **new trace** and does not fail the request. Each hop writes its own span id as the parent id before forwarding. The most common bug is a hop that drops the header (a proxy, an async queue hop, a thread-pool boundary), which splits the trace and orphans everything downstream (lab 6: after dropping the header, one request produced two traces).
</details>

**Q15.** Compare head-based and tail-based sampling. What does each cost and miss? How must aggregates be computed?

<details><summary>Answer</summary>

Head, probabilistic: the decision is made at the root before the request runs (e.g. 1%), propagated in the flag; near-zero overhead and consistent across services, but blind to rare events: a failure in 0.1% of requests at 1% sampling is kept once in 100,000 requests, and any particular error trace is kept with probability 1%. Tail: decided after the trace completes in a collector; keeps all errors and slow traces plus a small random fraction, at the price of buffering every span for the decision window (30 MB/s x 30 s is about 1 GB per collector), routing all spans of a trace to the same collector, added latency, and a stateful component that can itself overload. Sampling bias: kept traces over-represent bad requests, so never compute aggregates (average latency, error rate) from them; compute from metrics, which are never sampled, and use traces for individual explanations.
</details>

**Q16.** What is a canonical log line, and what are the rules for PII in telemetry?

<details><summary>Answer</summary>

One structured (JSON) record per request, accumulated through the request and emitted at the end, with route, status, duration, tenant or tier, cache hit/miss, dependency timings, build sha, error cause, and the trace id. It is cheap to store compared with 15 scattered lines and, in an event store, answers most debugging questions by group-by. PII: logs are a data store and carry the same obligations (erasure, retention, access control). Redact at the source with an **allow-list** of fields (not a deny-list of patterns); never log request bodies, Authorization headers, cookies, tokens, card numbers or raw emails (hash or truncate); keep verbose logs for days, audit logs longer. Logging must not block request threads: bounded async buffer that drops and counts.
</details>

**Q17.** A service's server-reported p99 is 60 ms but users report 500 ms and 503 errors under load. Explain, and say what to measure instead.

<details><summary>Answer</summary>

The server timer measures service time, from handler start; time spent in the accept queue, a bounded request queue, or a saturated listener is invisible to it. In lab 10, an 8-worker backend with 50 ms service time and a 64-slot queue has capacity 160 req/s; above it the client sees about `50 ms + 64/160 s = 0.45 s` and then 503s, while the backend's own p99 stays about 60 ms. Measure from the caller (load balancer, client, synthetic probe), and export **queue wait time** and in-flight, rejected and timed-out counts as saturation signals. This is coordinated omission on the server side (module 02).
</details>

**Q18.** Why is latency a hockey-stick in utilization, and what does that imply for what you alert on?

<details><summary>Answer</summary>

For an M/M/1 queue mean sojourn is `S/(1 - rho)`: 2x the service time at 50% utilization, 5x at 80%, 10x at 90%; waiting time and its variance explode as utilization approaches 1. (Lab 10's simulator for 8 servers: mean sojourn 1.01x, 1.09x, 1.45x, 2.04x service time at utilizations 0.5, 0.75, 0.9, 0.95.) Utilization is a lagging, averaged indicator; **saturation** (queue wait, run queue, pool wait time, consumer lag in seconds, cgroup CPU throttling) leads the pain. Alert on saturation and on a forecast of headroom at peak, and track the capacity knee measured by a ramped load test.
</details>

**Q19.** Walk through the debugging bisection for "p99 doubled at 10:14". What does each step rule out, and what do constant-valued latency modes tell you?

<details><summary>Answer</summary>

(1) When: exact onset on a fine scale, overlaid with deploys, flags, traffic, dependencies (a step at a deploy is a change problem; a ramp with traffic is capacity; periodic is cron, GC or compaction; drift is a leak or growth). (2) How bad and for whom: shifted distribution (shared slow component) versus a new mode (a timeout, retry or slow path with a constant). (3) Which slice: route, version, instance, zone, tenant; one value carrying all the excess bisects the fleet, uniform means a shared cause. (4) Which dependency or resource: compare client-side latency of each outgoing call, compute span self-time; unaccounted time means queueing, locks or GC, so switch to USE and profiles. (5) Diff about 20 slow versus 20 fast traces. (6) A falsifiable hypothesis, tested one at a time. (7) Verify the fix with the same instrument. Fingerprints: about 1 s is a TCP SYN retransmit or client timeout, about 200 ms is Linux's minimum retransmission timeout, about 40 ms is Nagle plus delayed ACK, about 5 s is a typical DNS or client timeout.
</details>

**Q20.** Describe incident roles, the "mitigate before diagnose" rule, and the metrics of response. Why are mean times a poor target?

<details><summary>Answer</summary>

Roles: Incident Commander (owns the incident, assigns, decides, does not debug), operations lead (the only one who changes production), communications lead (updates on a cadence), scribe (timestamped timeline). Mitigate first, in order of speed and safety: roll back the last change, turn off a flag, fail over, shed load or degrade, add capacity, restart (after capturing a dump or profile); understanding continues afterward from retained data. Metrics: TTD, TTA, TTM, TTR; track TTD and TTM, which burn-rate alerting, rollbacks and runbooks improve. Incident durations are heavy-tailed, so the mean is dominated by one outlier and invites gaming; track distributions, not MTTR as a KPI.
</details>

**Q21.** What makes a postmortem blameless and useful? What goes in a runbook, and how do runbooks rot?

<details><summary>Answer</summary>

Blameless: the aim is system change, so engineers must be safe to report what happened; "human error" is a starting point (why did the system make the error easy and detection slow?), never a root cause; look for contributing factors (complex systems fail through co-occurring latent faults). Content: summary, impact (users, duration, budget burned), detection (what *should* have caught it), UTC timeline with evidence, contributing factors, what went well and badly, where we got lucky, action items with owner, priority, due date and ticket, classified detect/mitigate/prevent; review within about 5 business days; follow items to closure. Runbook per alert: user-facing meaning, first 5 minutes with exact commands and expected results, mitigations in order, how to verify, escalation, links; written for a tired engineer. Rot: they decay unless exercised: run each in a game day at least twice a year and update after every incident that needed missing knowledge; automate any step repeated more than a few times.
</details>

**Q22.** List five ways the observability stack itself fails, and what keeps the stack from being blind during the incident it should catch.

<details><summary>Answer</summary>

Cardinality explosion (Prometheus OOM, scrape timeouts, bill spike); silent scrape failure (flat lines, alerts that never fire); an alert that never fires (wrong label match, a renamed metric, `rate` on a series that never existed because it was not pre-registered); alert flapping (noisy threshold, short `for`); broken trace propagation (a hop drops the header); telemetry overload of the application (synchronous exporters, unbounded queues); sampling blind spots; clock skew. Not being blind: run monitoring outside the failure domain of what it watches, keep external synthetic probes, run two Prometheus replicas, a Watchdog alert plus an external dead-man's-switch, `promtool test rules` in CI, a chaos drill for each alert, and the standing rule that your telemetry must reconcile with an external load generator within a few percent (labs 2 and 5).
</details>

---

## Part 2: Interview prompts

Time-box each to 30-40 minutes aloud with a whiteboard. Use the same scoring rubric for all four.

### Prompt 1: "Design the monitoring and alerting for a checkout service."

You own `checkout`: 2,000 req/s at peak, a payments provider, an inventory service and Postgres. There is no monitoring yet. Walk me from zero to "the on-call sleeps at night and I trust the page when it comes."

Strong answer signals: starts with users and critical journeys, not tools; SLIs as good/valid ratios (availability and latency at the edge, plus a freshness or correctness SLI for orders); proposes an SLO from user tolerance and dependency ceilings (serial availability math), explains the budget in minutes and requests and the error-budget policy; RED on the service, dependency metrics, USE on pools and queues; multi-window burn rate with the 14.4/6/1 table and the *reason* for each window; symptom pages, cause tickets, Watchdog, `up`/`absent`; runbooks linked; histograms with boundaries at SLO thresholds; cardinality discipline; tracing with propagation and tail sampling for errors; synthetic probes for low-traffic hours; game day before launch.

Red flags: a list of tools, "alert if CPU > 80%", averaged percentiles, no SLO, SLO of 100% or "whatever we get today", logging everything with PII.

### Prompt 2: "p99 doubled at 10:14. What do you do?"

Dashboard: latency p99 180 ms to 420 ms at 10:14, error ratio flat, traffic flat. A deploy of `orders` v2.7 went to canary at 10:12 and to 100% at 10:14. Diagnose and act.

Strong answer signals: **mitigate first** (the change is hours old and a rollback is available), while preserving evidence; then bisects: when (annotation), how (heatmap: new mode versus shifted), which slice (route, version, instance), which dependency or span, slow-versus-fast trace diff (`cache.hit=false`, a serial call), a falsifiable hypothesis ("v2.7 changed the cache key, collapsing the hit ratio"), verification by the same instrument; knows the constant-valued fingerprints (about 1 s SYN retransmit, 200 ms RTO, 40 ms Nagle); asks what in the telemetry would have caught it at the canary (canary-versus-baseline comparison, required sample size); closes with blameless postmortem items classified detect/mitigate/prevent.

Red flags: staring at CPU graphs; debugging before mitigating; restarting without capturing a profile; "add more servers".

### Prompt 3: "Our on-call is drowning. Fix the alerting."

140 alerts per week, 90% self-resolve; the team ignores the channel; last month a real replication-lag incident was acknowledged and ignored for 25 minutes. Product wants a "five nines" SLO. Propose a plan for the next quarter.

Strong answer signals: measures first (pages per shift, percentage actionable, time to ack, night pages) and a weekly alert review where every non-actionable page becomes a bug against the alert; defines SLIs/SLOs per service with product, treats the SLO as a negotiation (cost of each nine: five nines is 26 seconds per 30 days, so human response is impossible and the design must use automated failover), error-budget policy with teeth; replaces cause alerts with symptom burn-rate alerts and keeps a few cause alerts with lead time (disk forecast, replication broken); routing by severity (page/ticket/none), grouping and inhibition; Watchdog; unit tests for rules; runbooks and automation of repeated steps; tracks pager load as a metric (cap about 2 incidents per 12-hour shift); rollout in shadow (ticket-only) before paging.

Red flags: "just raise the thresholds"; promising five nines; deleting alerts without replacing coverage; no owner per alert.

### Prompt 4: "Design the telemetry platform for 500 services."

Metrics, logs and traces for 500 microservices on Kubernetes, 20,000 pods peak, 10 million active series today and growing 30% per quarter. Budget constraint: telemetry may cost at most 10% of infrastructure spend. The Prometheus is OOM-ing weekly.

Strong answer signals: sizing math (series x bytes, samples per second, disk = retention x rate x about 1.5 B), federation or sharding by team or service with remote-write to a long-term store (Thanos, Mimir, VictoriaMetrics) and HA pairs, recording rules and downsampling; cardinality governance (label review in CI, `sample_limit` and `label_limit`, per-team series budgets with showback, a TSDB-status dashboard, drop unused metrics at scrape); logging pipeline with levels, sampling with weights, PII allow-lists and retention tiers; tracing with context propagation standards (W3C), tail sampling collectors routed by trace id, exemplars to link metrics to traces; paved-road libraries so instrumentation is consistent; platform SLOs for the telemetry system itself (ingest freshness, query availability); failure-domain separation and a Watchdog.

Red flags: "buy bigger instances"; one global Prometheus; per-user labels; no cost model or ownership of the bill.

### Scoring rubric (all prompts)

Score each dimension 0-4 (0 absent, 1 mentioned, 2 correct but generic, 3 correct with quantification and trade-offs, 4 teaches the interviewer something). Total out of 32.

| Dimension | What a 3-4 looks like |
|---|---|
| User-first framing | Begins with users, journeys, SLIs; ties every signal to a decision |
| Quantification | Budget in minutes and requests, burn-rate arithmetic, series, bytes, GB/day, sample sizes, with units and stated assumptions |
| Mechanism accuracy | Correct about histograms and aggregation, rate windows, burn-rate windows, sampling and propagation; no averaged percentiles |
| Alert design | Symptom-based, multi-window, actionable, tested, owned, with runbooks; understands low-traffic and absence cases |
| Diagnosis method | Mitigate first; bisects by time, slice, dependency; falsifiable hypotheses; verifies with the same instrument |
| Failure modes of the stack | Cardinality, silent failures, monitoring in the failure domain, propagation breaks, sampling blind spots, Watchdog |
| Cost and operability | Cardinality and log budgets, retention tiers, sampling; on-call load, runbooks, game days, postmortems |
| Communication | Structured, states assumptions, checks understanding, concise at a whiteboard, admits uncertainty |

Interpretation: 26-32 staff-level; 20-25 senior; 14-19 mid-level with gaps (usually missing quantification or the stack's own failure modes); under 14 revisit sections 3, 8, 9 and 13 and redo labs 4, 5 and 8.
