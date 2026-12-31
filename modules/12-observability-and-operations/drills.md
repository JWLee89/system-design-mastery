# Module 12 drills: Observability and operations

Eighteen drills: error-budget and burn-rate arithmetic, percentile and histogram reasoning, cardinality and storage estimates, capacity, sampling and cost, "what happens when X fails", and diagnosis exercises. Work each one on paper first. Every numeric answer below was computed twice; if you disagree, recompute before you read the explanation (a disagreement is usually a unit slip: percent versus ratio, minutes versus hours, 30-day versus 28-day windows).

Conventions: a 30-day window is 720 hours, 43,200 minutes, 2,592,000 seconds. A burn rate is `error ratio / (1 - SLO)`. Percentages as ratios: 0.1% is 0.001.

---

## Drill 1: One incident against an error budget

A service has SLO 99.95% over 30 days and averages 250 req/s. An incident returns 5xx for 4% of requests for 18 minutes. (a) How many failed requests is the monthly budget? (b) How many failed in the incident? (c) What fraction of the budget did it consume, and what was the burn rate? (d) At that burn, how long until the whole budget is gone?

<details><summary>Answer</summary>

(a) Requests per month `250 x 2,592,000 = 648,000,000`. Budget `0.0005 x 648,000,000 = 324,000` failed requests (equivalently 21.6 minutes of full outage: `0.0005 x 43,200`).

(b) The incident has `250 x 18 x 60 = 270,000` requests; 4% failed: **10,800**.

(c) `10,800 / 324,000 = 3.33%` of the budget. Burn rate `0.04 / 0.0005 = 80`. Cross-check with the formula `burn x duration / window = 80 x (18/60 h) / 720 h = 24/720 = 3.33%`. Same answer, two ways.

(d) `720 h / 80 = 9 hours`. If the incident had lasted 9 hours, it would have spent the entire budget. A burn of 80 on a 30-day SLO is far above the 14.4 page threshold, so this incident pages (about `14.4/80 x 60 = 10.8` minutes after onset for the 1 h/5 m rule; check it).
</details>

---

## Drill 2: The average of p99s

Two replicas: A served 90,000 requests with latencies uniform in 10-30 ms; B served 10,000 requests uniform in 500-1,500 ms. (a) p99 of each. (b) The average of the two p99s and the traffic-weighted average. (c) The true p99 of all 100,000 requests. (d) Which merge-safe quantity would you export instead of per-replica p99?

<details><summary>Answer</summary>

(a) For a uniform distribution on [lo, hi], `p99 = lo + 0.99 (hi - lo)`. A: `10 + 0.99 x 20 = 29.8 ms` (about 30). B: `500 + 0.99 x 1000 = 1,490 ms`.

(b) Plain average: `(29.8 + 1,490)/2 = 759.9`, about **760 ms**. Weighted by traffic: `0.9 x 29.8 + 0.1 x 1,490 = 26.8 + 149 = 175.8`, about **176 ms**. Both are wrong.

(c) Rank 99,000 of 100,000. A supplies the first 90,000 values (all at most 30 ms). The 99,000th value is the `99,000 - 90,000 = 9,000`th of B's 10,000, B's 90th percentile: `500 + 0.9 x 1000 = 1,400 ms`. True p99: **1,400 ms**.

(d) Cumulative bucket counters (a histogram with the same boundaries on every replica, or a mergeable sketch). Sum the buckets across replicas, then compute the quantile. The errors above: 760 ms understates the truth by 46%, 176 ms by 87%; neither describes a request that occurred.
</details>

---

## Drill 3: `histogram_quantile` by hand

A route histogram with boundaries 0.1, 0.25, 0.5, 1 s plus `+Inf` has, over the window, 1,000 observations: 400 at most 0.1 s, 500 in (0.1, 0.25], 90 in (0.25, 0.5], 10 in (0.5, 1]. Compute the PromQL estimates of p50, p95 and p99 and the fraction under 0.25 s. Then suppose every request in (0.25, 0.5] really took 0.26 s: what is the error of the p95 estimate?

<details><summary>Answer</summary>

Cumulative counts: `le=0.1` 400, `le=0.25` 900, `le=0.5` 990, `le=1` 1,000. Linear interpolation inside the bucket that contains the target rank.

* p50: rank 500 is in (0.1, 0.25] (cumulative 400 to 900). `0.1 + (500 - 400)/(900 - 400) x 0.15 = 0.1 + 0.2 x 0.15 = 0.13 s`.
* p95: rank 950 is in (0.25, 0.5] (cumulative 900 to 990). `0.25 + (950 - 900)/90 x 0.25 = 0.25 + 0.5556 x 0.25 = 0.3889 s`.
* p99: rank 990 is exactly the top of that bucket: `0.25 + (990 - 900)/90 x 0.25 = 0.5 s`.
* Fraction under 0.25 s: `900/1000 = 90%`, exact (the boundary is on a bucket edge, no interpolation).

If those 90 requests all took 0.26 s, the true p95 is **0.26 s** (the 950th value is in that group) and the estimate 0.389 is a **50% overestimate**. The estimator assumes a uniform spread, so it can only be trusted to within the bucket width. Fix: a boundary at each SLO threshold and finer buckets around it.
</details>

---

## Drill 4: Cardinality arithmetic

A request histogram has 12 finite buckets (so 15 series per label set: 12 + `+Inf` + `_sum` + `_count`). Labels: 45 distinct (route, method) pairs, `code` as 3 classes, `instance` with 60 pods. (a) Series count. (b) Memory at 3 KB and 8 KB per series. (c) Someone changes `code` from 3 classes to 9 full status codes (assume all combinations occur). New series and memory. (d) Name two changes that cut the cost by 20x or more without losing the SLI.

<details><summary>Answer</summary>

(a) `45 x 3 x 15 x 60 = 121,500` series.

(b) `121,500 x 3 KB = 364,500 KB`, about **365 MB**; at 8 KB, `972,000 KB`, about **972 MB**.

(c) `45 x 9 x 15 x 60 = 364,500` series, 3x more: **1.09 GB to 2.92 GB** (`364,500 x 3 KB = 1,093,500 KB`; `x 8 KB = 2,916,000 KB`).

(d) (1) Do not carry `instance` on the histogram: aggregate in the service tier or drop it with a recording rule and keep `instance` only on a few gauges (60x fewer series). (2) Drop the buckets nobody queries (keep boundaries at SLO thresholds) and use classes, not codes. Also valid: shard by service so one team's mistake cannot take everyone's monitoring down, and set `sample_limit`.
</details>

---

## Drill 5: Prometheus disk

2 million active series, 30 s scrape interval, 30 days retention, about 1.5 bytes per compressed sample. How much disk? What if retention is 15 days and the interval is 15 s?

<details><summary>Answer</summary>

Samples per second `2,000,000 / 30 = 66,667`. Samples in 30 days: `66,667 x 2,592,000 = 1.728 x 10^11`. Bytes: `1.728 x 10^11 x 1.5 = 2.592 x 10^11 B`, about **259 GB**.

For 15 days at 15 s: samples per second `2,000,000/15 = 133,333`; seconds `1,296,000`; samples `1.728 x 10^11` (same count: twice the rate for half the time); also about **259 GB**. The lesson: disk scales with `series x (retention / interval)`. WAL and head blocks add overhead (plan for 20-50% extra), and the planning figure of 1-2 bytes per sample is approximate and depends on how smoothly values change.
</details>

---

## Drill 6: Page thresholds for different SLOs

(a) Give the error-ratio thresholds of the three burn alerts (14.4, 6, 1) for SLO 99.5% and for 99.99%. (b) For a *total* outage (100% errors), how long until the fast rule's 1-hour window crosses the page threshold at 99.9% and at 99.99%? (c) What is the practical consequence for a 99.99% service?

<details><summary>Answer</summary>

(a) Threshold = `burn x (1 - SLO)`.

| SLO | Budget | 14.4x | 6x | 1x |
|---|---|---|---|---|
| 99.5% | 0.005 | 0.072 (7.2%) | 0.030 (3%) | 0.005 (0.5%) |
| 99.99% | 0.0001 | 0.00144 (0.144%) | 0.0006 (0.06%) | 0.0001 (0.01%) |

(b) The 1-hour average with 100% errors since `t` is `t/60 min`. It reaches the threshold `T` when `t = T x 60 min`. At 99.9% (T = 0.0144): `0.0144 x 60 = 0.864 min = 51.8 s`. At 99.99% (T = 0.00144): `0.00144 x 3600 s = 5.2 s`. (The 5-minute window crosses much sooner, so the long window is the limiter.)

(c) A 99.99% budget is 4.32 minutes per month; a human cannot even acknowledge, find the laptop, and decide in that time. Detection at 5 seconds is useless unless the response is automated (failover, rollback). It also means a 0.144% error ratio is already a page: at 10 req/s that is 4.3 failures per 5 minutes, which is statistically fragile, so you need volume guards.
</details>

---

## Drill 7: Detection time versus burn rate

SLO 99.9%, 30 days. For error ratios 2%, 3.6%, 5% and 10% (sustained, starting at t = 0), when does the 1 h/5 m rule (14.4) page, and what fraction of the budget has burned by then? When would the 6 h/30 m rule (6) page a 0.7% ratio?

<details><summary>Answer</summary>

Burn `B = ratio / 0.001`: 20, 36, 50, 100. The 1-hour window average reaches the threshold when `B x t/60 = 14.4`, so `t = 14.4/B x 60 min`.

| Ratio | Burn B | Page at | Budget burned by then (`B x t / 720 h`) |
|---|---|---|---|
| 2% | 20 | 43.2 min | `20 x 0.72/720 = 2.0%` |
| 3.6% | 36 | 24.0 min | 2.0% |
| 5% | 50 | 17.3 min | 2.0% |
| 10% | 100 | 8.64 min | 2.0% |

The budget burned at detection is always 2%: it is the design property of the 14.4/1 h rule (`14.4 x 1/720`). For 0.7% (burn 7): the fast rule never fires (7 < 14.4). The 6-hour window reaches `6 x 0.001 = 0.006` when `0.007 x t / 6 h = 0.006`, so `t = 5.14 h` (the 30-minute window is already above 0.006 by then). Budget burned by then `7 x 5.14/720 = 5.0%`, which is again the design property of the 6x/6 h rule. A test with `promtool` gave 309-310 minutes in the lab (theory 308): see lab 4.
</details>

---

## Drill 8: Low-traffic arithmetic

SLO 99.9%. A service gets 20 requests per minute. (a) How many failures in an hour does it take for the 14.4x rule's long window to exceed threshold? (b) What does a single failed request do? (c) At 1 request per minute, what does a single failure do? (d) Name two mitigations.

<details><summary>Answer</summary>

(a) Requests per hour `20 x 60 = 1,200`. Threshold ratio `14.4 x 0.001 = 1.44%`; `0.0144 x 1,200 = 17.28`, so **18 failures** within the hour (and the 5-minute window must also be above threshold).

(b) One failure: `1/1,200 = 0.083%` (burn 0.83) in the hour; `1/100 = 1%` (burn 10) in the 5-minute window (100 requests). Neither crosses 14.4: no page. Two failures in 5 minutes: 2% in the short window but `2/1,200 = 0.17%` in the long one: no page.

(c) At 1 request per minute: 60 requests per hour; one failure is `1/60 = 1.67%`, burn **16.7**, above 14.4; in the 5-minute window (5 requests) it is 20%. **One failed request pages.** (This is the third test of lab 4.)

(d) Add a traffic floor to the rule (`and sum(increase(...[1h])) > 100`), generate steady synthetic traffic so the denominator is large, lengthen windows (a longer-window ticket instead of a page), or alert on counts of failures in addition to the ratio.
</details>

---

## Drill 9: Alert audit and pager arithmetic

An on-call rotation received 140 alerts last week; 126 resolved themselves without action. The team has a policy of at most 2 pages per 12-hour shift. (a) Precision of the alerting? (b) Pages per shift now, and after removing the non-actionable alerts? (c) A page needs 30 minutes of follow-up; how many person-hours of follow-up per week are wasted now? (d) Which three alert attributes would you require before an alert may page?

<details><summary>Answer</summary>

(a) Actionable = 14, precision `14/140 = 10%`.

(b) A week has `7 x 2 = 14` shifts of 12 hours. Now `140/14 = 10` pages per shift, five times the cap. After deletion, `14/14 = 1` per shift, within the policy (assuming the 14 are all legitimately page-worthy, and that deletion does not delete real coverage: replace them with symptom alerts, do not just delete).

(c) `126 x 0.5 h = 63 person-hours` per week, more than one full-time engineer's week, spent on noise.

(d) Urgent (cannot wait for morning), actionable (a human can do something now, with a runbook), and user-visible or imminently so (symptom or budget burn, not a cause like CPU). Also novel: if a known condition recurs, automate it.
</details>

---

## Drill 10: Tail-based sampling sizing

4,000 requests per second, 10 spans each, 600 bytes per span. (a) Span bytes per second and per day if everything is kept. (b) A tail sampler buffers every trace for 20 s before deciding; how much memory, in total and across 4 collectors (routed by trace id)? (c) Policy: keep all errors (0.5% of traces) and slow traces (1%, disjoint from errors), plus 1% of the rest. Daily storage? (d) Head sampling at 1%: storage and the chance that a given error trace is kept?

<details><summary>Answer</summary>

(a) `4,000 x 10 x 600 B = 24,000,000 B/s = 24 MB/s`; per day `24 MB x 86,400 = 2.0736 TB`.

(b) `24 MB/s x 20 s = 480 MB` total; `/4 = 120 MB` per collector (plus overhead for indexes and the fact that long traces stay longer: size with 2-3x headroom). All spans of a trace must reach the same collector; otherwise the sampler cannot see the whole trace.

(c) Fraction kept: `0.005 + 0.01 + 0.985 x 0.01 = 0.02485` (2.485%). Storage `2.0736 TB x 0.02485 = 51.5 GB/day`.

(d) `2.0736 TB x 0.01 = 20.7 GB/day`, but an error trace is kept with probability **1%**: 99 of 100 error traces are lost. Tail sampling pays 31 GB/day more to keep every error and slow trace. Aggregates must come from metrics, never from the kept traces (they over-represent bad requests).
</details>

---

## Drill 11: Log volume and cost

8,000 req/s, one canonical log line of 350 bytes per request. (a) GB per day. (b) Monthly cost at $0.50 per GB ingested. (c) Policy: keep all 5xx and requests over the p99 (together about 2% of lines) plus 1% of the rest; volume and monthly cost. (d) A sampled event stands for how many events, and how do you estimate the total request count from the kept lines?

<details><summary>Answer</summary>

(a) Lines per day `8,000 x 86,400 = 691,200,000`; bytes `691.2 x 10^6 x 350 = 2.4192 x 10^11 B` = **241.9 GB/day**.

(b) `241.92 x $0.50 = $120.96` per day, `x 30 = $3,629` per month.

(c) Kept fraction `0.02 + 0.98 x 0.01 = 0.0298` (about 3%): `241.92 x 0.0298 = 7.2 GB/day`, `$3.60/day`, about **$108/month**: a 33x reduction.

(d) Each *sampled* (boring) event stands for `1/0.01 = 100` events; each always-kept event stands for 1. Total requests estimate = `(always-kept count) + 100 x (sampled boring count)`; write the weight into the event at emission time so the estimate stays correct if the rate changes later. Standard error of the sampled part is about `1/sqrt(kept)`: 4,300 kept boring events estimate 430,000 requests within about 1.5%.
</details>

---

## Drill 12: Canary sample size and Little's law

(a) A canary gets 2% of 200 req/s. Rule of thumb: you need about 10 expected bad events to trust an error-ratio comparison. How long to detect a 1% error ratio? (b) Service A handles 400 req/s at 250 ms mean latency with a 64-thread worker pool. Expected in-flight requests, and the throughput limit of the pool? What does the in-flight gauge show once the pool saturates?

<details><summary>Answer</summary>

(a) Canary rate `0.02 x 200 = 4 req/s`. To expect 10 failures at 1%, you need `10/0.01 = 1,000` requests, `1,000/4 = 250 s`, about **4.2 minutes**. At a 0.1% regression you need 10,000 requests, 2,500 s (42 minutes): a 2% canary cannot reliably detect small regressions quickly, which is why canary duration and traffic fraction are chosen together.

(b) Little's law: `L = lambda x W = 400 x 0.25 = 100` requests in flight, but the pool holds only 64. Maximum throughput `64 / 0.25 = 256 req/s` (assuming latency does not grow). At 400 req/s demand, the pool is saturated: the in-flight gauge **flat-lines at 64**, a queue builds in front of it (the accept queue and listener backlog, invisible to in-process timers), latency grows without bound until timeouts or the queue limit, and throughput stays near 256. The leading signal is queue wait or "pool at max for N minutes", not CPU.
</details>

---

## Drill 13: Capacity from a measured knee

A load test finds one instance's knee at 160 req/s (the point where p99 breaks the SLO). Policy: run at no more than 70% of the knee, with N+1 redundancy. Daily peak is 900 req/s. (a) Instances needed? (b) With 10 instances, what utilization of the knee remains at peak if one instance is lost? (c) Alert design: what forecast alert gives a ticket before you run out?

<details><summary>Answer</summary>

(a) Per-instance target `0.7 x 160 = 112 req/s`. `900/112 = 8.04`, so 9 instances for peak; N+1 gives **10**.

(b) Lose one of 10: 9 left carry 900 req/s, `100 req/s` each, which is `100/160 = 62.5%` of the knee (89% of the 70% target): inside the knee with margin. (Check the worst case with the loss during a 1.5x peak: `1,350/9 = 150 = 94%` of the knee, no headroom: decide whether you design for that.)

(c) "Peak per-instance load as a fraction of the knee, projected 30 days ahead from growth (`predict_linear` over the daily-peak recording rule) exceeds 70%" at ticket severity, with enough lead time to provision. Also track saturation signals (queue wait, pool at max) because the knee depends on request mix.
</details>

---

## Drill 14: The serial dependency ceiling

Your service has hard (non-degradable) dependencies with availabilities 99.95%, 99.9% and 99.9%, all in series on the critical path. (a) The best availability you can promise. (b) Downtime per 30 days at that figure. (c) Can you offer a 99.9% SLO? What are your options?

<details><summary>Answer</summary>

(a) `0.9995 x 0.999 x 0.999 = 0.9995 x 0.998001 = 0.997502`, about **99.75%** (before counting your own failures).

(b) `(1 - 0.997502) x 43,200 min = 107.9 min`, about 1.8 hours.

(c) Not as stated: even with perfect code the ceiling is below 99.9%. Options: make a dependency degradable (cache, queue and retry, fallback answer, skip optional enrichments: README module 10), parallelize or hedge where dependencies are redundant, negotiate better dependency SLOs, or set the SLO at 99.5% and be honest. A hard dependency that is only on part of the traffic reduces the effect proportionally: compute per route.
</details>

---

## Drill 15: Fingerprints in a latency histogram

p50 is steady at 40 ms. The heatmap shows a faint second band at exactly 1.0 s containing 2% of requests, appearing after a network change. Another band, at about 200 ms, contains 0.3%. (a) How much does the mean rise because of the 1 s band? (b) Match each band to a likely cause. (c) What would you check first, and what is the quickest mitigation?

<details><summary>Answer</summary>

(a) `0.02 x 1,000 ms = 20 ms` extra, so the mean moves from about 40 to about 60 ms, a change small enough to hide in daily variation, while the p99 is now about 1 s (2% of requests are in the band, more than the 1% tail). Never alert on the mean.

(b) A constant-valued mode is a timer: about **1 s** is the initial TCP SYN retransmission timeout (or a one-second client or resolver timeout; a lost SYN), about **200 ms** is Linux's minimum retransmission timeout (a lost data packet), about 40 ms would be the Nagle/delayed-ACK interaction, about 5 s a typical DNS or client timeout default.

(c) First compare by slice (zone, instance, version) to see if the lost packets come from one path or host (the "network change" is the prime suspect: compare before and after). Check retransmit and drop counters on hosts and load balancers (`netstat -s`, interface drops, conntrack-table fullness), and DNS latency. The quickest mitigation is to roll back the network change; second, drain the affected path. You can reproduce a lost-SYN or dropped-connection symptom with `sdm proxy` `drop_rate` in a lab.
</details>

---

## Drill 16: Read an incident timeline and extract the numbers

Timeline (UTC), SLO 99.9% over 30 days: 02:10 a bad config starts returning 5xx for 2% of requests. 02:54 the fast burn alert pages. 02:57 the on-call acknowledges. 03:05 diagnosis: the config push at 02:09 is identified. 03:12 rollback completes and errors stop. 03:20 the incident is declared resolved after a monitoring period. (a) TTD, TTA, TTM and TTR, measured as is customary. (b) Budget consumed. (c) Which was the slowest step, and what are two action items in the *detect* and *mitigate* classes?

<details><summary>Answer</summary>

(a) TTD (onset to page) `02:10 -> 02:54 = 44 min` (theory for burn 20: 43.2 min). TTA (page to ack) 3 min. TTM (onset to mitigation) `02:10 -> 03:12 = 62 min`, or 18 min from the page. TTR (onset to resolve) 70 min.

(b) Burn `0.02/0.001 = 20` for 62 minutes: `20 x (62/60 h)/720 h = 20.67/720 = 2.87%` of the budget (about 1.24 of the 43.2 budget minutes).

(c) The slowest step was **detection** (44 of the 62 minutes). Detect: add a faster signal for config pushes, for example a canary step on config changes with an error-ratio gate, and a faster burn rule for 2%-class incidents (a 2% outage is burn 20, which the 1 h/5 m rule catches only after 43 minutes by design; a 15 min/1 min rule at burn 14.4 would still need 0.72 x 15 = 10.8 minutes: pick based on your page budget). Mitigate: the config was identified at 03:05 but rollback took 7 minutes: make config rollback one command with a dry run, and put "recent changes" on the overview dashboard so the 02:09 push is visible in minute 1 (the deploy annotation).
</details>

---

## Drill 17: What happens when the monitoring fails

For each failure, say what the on-call sees, what is lost, and the mitigation: (a) the single Prometheus crashes and takes 10 minutes to restart; (b) a target's `/metrics` hangs forever; (c) Alertmanager is unreachable from Prometheus; (d) the service stops logging because the log pipe is full.

<details><summary>Answer</summary>

(a) Dashboards show a 10-minute gap; **no alerts evaluate during the gap** (no rules run), so an incident that begins and ends inside it is invisible, and one that begins inside it pages 10 minutes late plus the window fill time. Counters are not lost (the next scrape after restart still carries totals, so `rate()` over later windows is right), but the WAL replay lengthens the restart. Mitigation: two identical Prometheus replicas (deduplicated in Alertmanager), alert on `up{job="prometheus"}` from the *other* replica or an external probe, run it outside the failure domain of what it monitors.

(b) The scrape times out after `scrape_timeout` (default 10 s; here 5 s). `up == 0` for that target, its series go stale, and any burn alert based on it sees missing data rather than errors: a silent hole. Mitigation: alert on `up == 0` and `absent()`, set `scrape_timeout` below the interval, bound `/metrics` work in the service and keep it off the request path.

(c) Alerts fire in Prometheus (visible at `/alerts`) but nobody is notified: **a silent failure of the notification path**. Mitigation: a Watchdog alert that always fires and an external dead-man's-switch that pages when it *stops* arriving; monitor `prometheus_notifications_dropped_total` and `alertmanager_up`.

(d) If logging is synchronous the request threads block (the service itself degrades). If asynchronous and dropping, you lose the logs during exactly the incident that fills the pipe. Mitigation: a bounded buffer that drops and counts (alert on the drop counter), rate-limit repetitive lines, sample boring lines.
</details>

---

## Drill 18: Redraw the telemetry pipeline

From memory, draw the data path for one request in a service with metrics, logs and traces, from the application to a human, and mark **five places where data can be lost or distorted**, each with the signal that tells you it happened.

<details><summary>Answer</summary>

```
 app (counters, histograms, spans, JSON log line)
   |  (1) in-process buffers: bounded, drop-and-count
   |-- /metrics (pull, 5-15 s) ----------> Prometheus --(rules)--> Alertmanager --> pager/chat --> human
   |-- OTLP spans (push, batched) -------> collector (tail sampling) --> trace store (Jaeger)
   '-- JSON stdout --> log shipper ------> log store (Loki/ES)
            Grafana reads all three; every alert links to a dashboard and a runbook
```

Five places (others are acceptable if justified):

1. **In-process exporters**: bounded queues drop when full; the drop counter (`otel_dropped_spans_total`, log-drop counter) must be exported and alerted.
2. **Scrape**: a failed or timed-out scrape leaves a gap and stale markers; signal `up == 0`, `scrape_duration_seconds`, `sample_limit exceeded`.
3. **Cardinality and limits**: a label explosion gets the target rejected or OOMs Prometheus; signal `prometheus_tsdb_head_series`, `scrape_samples_post_metric_relabeling`.
4. **Sampling**: a head sampler discards rare failures; a tail sampler needs all spans of a trace on one collector; signal: errors per minute in metrics versus error traces kept per minute.
5. **Notification path**: Alertmanager grouping, inhibition, silences or a dead webhook hide a page; signal: the Watchdog heartbeat, `alertmanager_notifications_failed_total`.

Also valid: propagation breaks at proxies and async hops (orphan root ratio), clock skew (child before parent), and log redaction applied too late.
</details>
