# Module 12: Observability and Operations

Prerequisites: module 02 (percentiles, queueing, open-loop load, coordinated omission), module 10 (timeouts, retries, circuit breakers, degradation, game days) and the Docker stacks in `infra/README.md`. A built `sdm` binary helps (`cd tools && cargo build --release`). Time: 7 days at 1.5-3 hours per day.

Modules 00-11 taught you to build systems that scale and survive. This module teaches you to *know* what they are doing, to turn "something is wrong" into a diagnosis in minutes, and to run the thing with other humans at 3 a.m. Everything here is checked against a running stack: you will instrument a service, break it with `sdm`, and watch alerts fire (or fail to).

---

## 1. Why this matters: what goes wrong without it

1. **Customers are the monitoring system.** Dashboards show CPU and memory per host, all green. A bad config push makes 4% of checkouts return 500. Support tickets arrive 50 minutes later. There was no request-level success SLI, so nothing could be red.
2. **The alert that cried wolf.** 140 alerts per week, 90% self-resolving ("CPU > 80% for 1m"). The on-call mutes the channel. The one real page, a replication-lag alert, is acknowledged and ignored for 25 minutes. Pager fatigue is a *design* failure: the alerts did not demand a human decision.
3. **The average that hid the outage.** The dashboard plots mean latency. A stuck dependency delays 1% of requests by 8 s; the mean moves from 120 ms to about 200 ms, inside normal daily variation, while the p99 is 8 s and 1% of users time out. The team that does plot percentiles averages them across hosts, which is also wrong (section 3.5 shows why, with code).
4. **The bill.** A well-meaning engineer adds a `user_id` label to a request counter. 2 million active users x 40 routes x 5 status classes = 400 million series. Prometheus runs out of memory (about 3-8 KB per active series is a common planning figure, so 1-3 TB), the monitoring is down *during* the incident it was meant to catch. Cardinality is the first-order cost and failure driver of metrics systems.
5. **Heroics instead of process.** The incident takes 4 hours because three engineers debug in parallel without a commander, nobody rolls back the deploy that started it ("let's find the root cause first"), and no one tells customers anything. The fix was a one-line revert available at minute 6.

The common root: teams collect data *before* deciding which questions it must answer, and they build alerting before deciding what "working" means for a user.

---

## 2. Mental model

### 2.1 Monitoring vs observability

* **Monitoring** answers *predefined* questions: is the disk full, is p99 above 300 ms, is the queue growing? It handles *known-unknowns*: failure modes you have already imagined and instrumented. It is necessary and cheap.
* **Observability** is the property that you can answer *new* questions about internal state from external outputs, without shipping new code. The term comes from control theory (Kalman): a system is observable if its internal state can be inferred from its outputs. It targets *unknown-unknowns*: "why are requests from tenant 4471, on app version 2.3.1, using the EU region, slow only when the cart has more than 20 items?"

The operational difference is **dimensionality**. Pre-aggregated metrics let you slice only by the handful of labels you pre-chose (cardinality is expensive). Wide structured events and traces retain per-request detail with dozens of fields (including high-cardinality ones such as `user_id`, `build_sha`, `tenant`), so you can group and filter after the fact. A mature system uses both: metrics for cheap, always-on, alertable aggregates; events and traces for exploration.

### 2.2 The signals

| Signal | What it is | Cost driver | Best for | Weak at |
|---|---|---|---|---|
| **Metrics** | Numeric time series, pre-aggregated, labels | Active series count (cardinality) | Alerting, trends, SLOs, capacity, dashboards | Per-request detail, new questions |
| **Logs** | Discrete timestamped records | Bytes ingested and retained | Forensics, rare events, audit, "what exactly happened" | Aggregation at scale, causality across services |
| **Traces** | Causal tree of spans for one request | Spans/s kept (sampling) | Where time went, which dependency, cross-service causality | Rare/unsampled requests, aggregates |
| **Events** (wide, structured) | One rich record per unit of work | Events/s x fields | Arbitrary slicing, high-cardinality debugging | Cheap long retention |
| **Profiles** | Sampled stacks (CPU, heap, locks, off-CPU) | Sampling rate x retention | *Why* code is slow or leaking, after metrics say *which* service | Cross-service flow |

"Three pillars" is a useful inventory but a poor architecture: the value comes from **correlation** between the signals. A latency histogram bucket carries an *exemplar* (a trace id); a trace links to the logs carrying the same trace id; a span links to a profile. If a metric spike cannot be walked to a trace and then a log line in three clicks, you have three silos, not observability.

```mermaid
flowchart LR
    APP["Service<br/>instrumented code"] -- "/metrics (pull, every 15s)" --> PROM["Prometheus<br/>TSDB + rules"]
    APP -- "OTLP spans (push, batched)" --> COL["Collector<br/>sampling, batching"]
    APP -- "JSON lines on stdout" --> AGENT["Log shipper"]
    COL --> JAE["Jaeger<br/>trace store"]
    AGENT --> LOKI["Loki / Elasticsearch"]
    PROM --> AM["Alertmanager<br/>group, route, silence"]
    AM --> PAGE["Pager / chat"]
    PROM --> GRAF["Grafana"]
    JAE --> GRAF
    LOKI --> GRAF
    PAGE --> HUMAN["On-call<br/>runbook, dashboards"]
    GRAF --> HUMAN
```

### 2.3 Instrumentation cost model

Instrumentation is on the hot path. Planning numbers (approximate; measure on your hardware): an uncontended atomic counter increment costs a few ns to ~20 ns, but a counter shared by many cores costs far more from cache-line bouncing (shard per core or per thread when hot); a histogram `observe` is tens to a couple of hundred ns (bucket search plus two or three atomic adds); creating and exporting a sampled span costs on the order of a microsecond or more; an *unsampled* span that only propagates context should cost close to nothing. A log line with JSON formatting is ~1-10 µs and, if it hits a synchronous stdout pipe that is full, can block your request thread. Budget: telemetry should stay under about 1-3% of CPU; verify with a profile (section 7).

---

## 3. Metrics

### 3.1 Types

| Type | Semantics | Operations that make sense | Example |
|---|---|---|---|
| **Counter** | Monotonically increasing; resets to 0 on process restart | `rate()`, `increase()`; never graph the raw value | `http_requests_total` |
| **Gauge** | Goes up and down; a snapshot | `avg_over_time`, `max_over_time`, threshold, `deriv` | `queue_depth`, `in_flight`, `memory_bytes` |
| **Histogram** | Cumulative bucket counters + `_sum` + `_count` | `rate()` of buckets, then `histogram_quantile`; aggregable across instances | `http_request_duration_seconds` |
| **Summary** | Client-side streaming quantiles + `_sum` + `_count` | Read quantile directly; **cannot be aggregated** | rarely the right choice |

Why counters instead of rates: a counter survives missed scrapes (the next scrape still carries the total, so `rate()` over a window stays correct), and rate/ratio logic lives in the query, where you can change the window without redeploying. A gauge that stores "requests per second" loses information on every missed scrape and cannot be re-windowed. Never store a computed ratio at the source; ratios of sums are correct, averages of ratios are not (a 1 req/s instance at 50% errors and a 1000 req/s instance at 0% errors average to "25%", the truth is 0.05%).

### 3.2 Naming and units

Use base units: `_seconds`, `_bytes`, never milliseconds or megabytes. Counters end in `_total`. One metric name means one thing across all label values; do not encode the label in the name (`requests_get_total`). Prometheus text format and OpenMetrics (the standardized descendant, which makes the `_total` suffix and `# EOF` explicit) are the de facto wire formats; even non-Prometheus systems ingest them.

### 3.3 Cardinality: the cost model of metrics

Every unique combination of label values is a separate time series, stored and indexed separately. Active series = product of the cardinalities of the labels (for combinations that actually occur), times one for each histogram bucket plus `_sum` and `_count`.

Worked example. A request histogram with 11 finite buckets (14 series per label set including `+Inf`, `_sum`, `_count`):

| Label | Values |
|---|---|
| `route` (template, e.g. `/orders/:id`) | 50 |
| `method` | 5 |
| `code` (full status) | 10 |
| `instance` (pods) | 100 |

50 x 5 x 10 x 100 = 250,000 label sets x 14 = **3.5 million series**. In practice not all combinations occur (a GET is not a POST route), so maybe a third of that: still ~1 million. At a few KB of RAM per active series, ~3-8 GB for this one metric, before queries. Dropping `code` to a 3-value `class` (2xx/4xx/5xx), and `instance` out of the histogram (keep it on a few gauges) cuts it by two orders of magnitude.

Rules that prevent most explosions:

1. **Labels must have bounded, small domains known at design time.** Route *templates*, never raw paths (`/users/8817/orders` is unbounded). Status classes or the handful of codes you actually return.
2. **Never use** user id, session id, request id, email, IP, trace id, free-text error messages, or timestamps as a label. They belong in logs and events.
3. **Pre-register** series at startup (initialize counters to 0 for each known label set) so `rate()` works from the first error and `absent()` alerts are meaningful.
4. Put **limits** at the scrape: `sample_limit` and `label_limit` per scrape job in Prometheus make a misbehaving target fail its scrape (visible as `up == 0`) instead of poisoning the server.
5. Know where to look: the Prometheus TSDB status page and the `/api/v1/status/tsdb` endpoint list the highest-cardinality metrics and labels. Lab 7 makes you cause and diagnose an explosion.

For the cases where you really do need per-entity detail, you want an event/trace store (column-oriented, built for high cardinality), not a TSDB.

### 3.4 Which metrics: RED, USE, golden signals

| Method | Applies to | Signals | Origin |
|---|---|---|---|
| **RED** | Request-driven services | **R**ate (req/s), **E**rrors (failed req/s or ratio), **D**uration (latency distribution) | Tom Wilkie |
| **USE** | Resources (CPU, disk, NIC, pool, queue) | **U**tilization (busy fraction), **S**aturation (queued/waiting work), **E**rrors | Brendan Gregg |
| **Four golden signals** | Any user-facing system | Latency, traffic, errors, **saturation** | Google SRE book, ch. 6 |

RED tells you the *symptom* from the caller's side; USE tells you which *resource* is the cause. The golden signals are RED plus saturation. Two subtleties:

* **Measure latency of successes and failures separately.** A fast 500 (a dependency refused immediately) pulls the latency distribution down while the user is having a terrible time; a slow timeout drags it up. Label by outcome class, or alert on each.
* **Measure at the edge of the caller's experience**: at the load balancer or client, not only inside the process. A process that is wedged or crash-looping reports nothing at all; the absence of data is the symptom (`up == 0`, `absent(...)`).

### 3.5 Histograms, quantiles and why you cannot average percentiles

**A percentile is a property of a whole distribution; it is not additive.** Given the p99 of two groups you cannot compute the p99 of the union, because it depends on the group sizes and the shapes. Example: replica A serves 98,000 requests at 10-29 ms, replica B serves 2,000 at 900-1099 ms. p99(A) = 29 ms, p99(B) = 1.1 s. The mean of the two p99s is 568 ms: a number that describes no request that occurred. The true p99 of the union is ~1.0 s (2% of all requests are in B's range, so rank 99,000 lands inside B). Equally, you cannot get an hourly p99 by averaging twelve 5-minute p99s.

What *is* additive: bucket counts. If every instance exports the same bucket boundaries, summing the bucket counters across instances (and across time, via `rate()`/`increase()`) gives the bucket counts of the union; the quantile is computed *afterwards*. That is the entire reason for Prometheus histograms, and why summaries (pre-computed per-process quantiles) are a trap for fleets.

| | Histogram (explicit buckets) | Summary | Log-bucket / sketch (DDSketch, HDR, Prometheus native histograms) |
|---|---|---|---|
| Aggregable across instances | Yes (same boundaries) | No | Yes (merge = add buckets) |
| Quantile choice | At query time | Fixed at instrumentation | At query time |
| Error | Bounded by bucket width; linear interpolation within bucket | Configured rank error | Relative error bound, e.g. 1% |
| Cost | One series per bucket per label set | A few series per label set | Compact (sparse buckets) |
| Pitfall | Boundaries chosen badly | Cannot aggregate or re-window | Needs backend support |

**Bucket-boundary error, with numbers.** `histogram_quantile` assumes observations are uniformly spread inside the bucket containing the target rank. Suppose boundaries ... 100 ms, 250 ms, 500 ms, ... and every request takes 260 ms. All observations fall in (250, 500]; the p99 estimate is 250 + 0.99 x 250 = 497.5 ms, a 91% overestimate. If the true values are anywhere in the bucket, the estimate is only guaranteed to be inside the bucket. If the target quantile lies beyond the largest finite bucket, the function returns that bucket's upper bound: the estimate is *capped*, so a 30 s tail looks like "1 s" if your top finite bucket is 1 s. Design rules: (a) put a boundary exactly at each SLO threshold (then "fraction under 300 ms" is exact, no interpolation); (b) use roughly geometric spacing (factor 1.5-2.5) covering from the smallest plausible latency to well above your timeout; (c) 10-16 buckets is typical.

Log-bucket histograms get a *relative* error guarantee instead: bucket `i` covers `(g^(i-1), g^i]` with `g = (1+a)/(1-a)`; reporting the point `2 g^i / (g+1)` is within a factor `a` of any value in the bucket. For `a = 1%`, `g ~ 1.0202`, so covering 1 µs to 1 hour (~3.6e9 range) takes `ln(3.6e9)/ln(1.0202)` ~ 1,100 buckets at worst, sparse in practice. The following program implements this, and the merge that makes aggregation exact.

```rust
use std::collections::BTreeMap;

/// Log-bucketed histogram (DDSketch-style): bucket i holds values in (g^(i-1), g^i],
/// g = (1+a)/(1-a). Any quantile estimate has relative error <= a. Positive values only.
#[derive(Clone, Debug)]
pub struct LogHistogram {
    alpha: f64,
    ln_gamma: f64,
    buckets: BTreeMap<i32, u64>,
    count: u64,
    sum: f64,
}

impl LogHistogram {
    pub fn new(alpha: f64) -> Self {
        assert!(alpha > 0.0 && alpha < 1.0);
        let gamma = (1.0 + alpha) / (1.0 - alpha);
        Self { alpha, ln_gamma: gamma.ln(), buckets: BTreeMap::new(), count: 0, sum: 0.0 }
    }

    fn index(&self, v: f64) -> i32 {
        (v.ln() / self.ln_gamma).ceil() as i32
    }

    /// Midpoint-in-relative-terms estimate: 2*g^i/(g+1) is within alpha of every value in bucket i.
    fn value(&self, i: i32) -> f64 {
        let gamma = self.ln_gamma.exp();
        2.0 * (self.ln_gamma * i as f64).exp() / (gamma + 1.0)
    }

    pub fn record(&mut self, v: f64) {
        if !(v > 0.0) || !v.is_finite() {
            return; // a real implementation keeps a separate zero/invalid counter
        }
        *self.buckets.entry(self.index(v)).or_insert(0) += 1;
        self.count += 1;
        self.sum += v;
    }

    /// Merge is bucket-wise addition: associative, commutative, lossless.
    pub fn merge(&mut self, other: &LogHistogram) {
        assert!((self.alpha - other.alpha).abs() < 1e-12, "mismatched accuracy");
        for (&i, &c) in &other.buckets {
            *self.buckets.entry(i).or_insert(0) += c;
        }
        self.count += other.count;
        self.sum += other.sum;
    }

    pub fn quantile(&self, q: f64) -> Option<f64> {
        if self.count == 0 {
            return None;
        }
        // rank is 1-based: the smallest value with at least ceil(q*n) observations at or below it
        let rank = ((q * self.count as f64).ceil() as u64).max(1);
        let mut seen = 0;
        for (&i, &c) in &self.buckets {
            seen += c;
            if seen >= rank {
                return Some(self.value(i));
            }
        }
        None
    }

    pub fn count(&self) -> u64 { self.count }
    pub fn mean(&self) -> f64 { self.sum / self.count as f64 }
}

fn main() {
    // Two replicas: A is fast and busy, B is slow and nearly idle.
    let (mut a, mut b) = (LogHistogram::new(0.01), LogHistogram::new(0.01));
    for k in 0..98_000 { a.record(10.0 + (k % 20) as f64); }      // 10..29 ms
    for k in 0..2_000 { b.record(900.0 + (k % 200) as f64); }     // 900..1099 ms
    let avg_of_p99 = (a.quantile(0.99).unwrap() + b.quantile(0.99).unwrap()) / 2.0;
    let mut m = a.clone();
    m.merge(&b);
    println!("p99(A)={:.1} p99(B)={:.1}", a.quantile(0.99).unwrap(), b.quantile(0.99).unwrap());
    println!("average of p99s = {:.1} ms (wrong)", avg_of_p99);
    println!("p99 of merged   = {:.1} ms (right), n={}", m.quantile(0.99).unwrap(), m.count());
    println!("p99.5 of merged = {:.1} ms, mean={:.1}", m.quantile(0.995).unwrap(), m.mean());
}
```

Output (verified): `average of p99s = 568.5 ms (wrong)`, `p99 of merged = 1002.4 ms (right)`. Merge is bucket-wise addition, so it is associative and commutative: you can merge per-pod, per-minute sketches in any order, in any tree. Note what you pay: accuracy is relative (a 1% error at 1 s is 10 ms, at 1 ms is 10 µs), and histograms with different `alpha` cannot be merged.

**Percentile pitfalls beyond averaging.** (1) A p99 over 100 requests is the 2nd-worst request: statistically meaningless; use longer windows or lower quantiles for low-traffic services. (2) Fan-out amplifies tails: with N parallel calls the user sees the max, so P(at least one slow) = 1 - 0.99^N (63% at N=100; module 02). Watch the backend's p99.9 when fan-out is large. (3) Coordinated omission applies to *server-side* measurement too: a process measuring from "handler start" does not see time spent in the kernel accept queue or in a saturated listener; measure from the caller when you can (module 02).

---

## 4. Prometheus: data model, exposition, PromQL

### 4.1 Data model and architecture

A series is identified by `metric_name{label1="v1", ...}`; each sample is `(timestamp_ms, float64)`. Prometheus **pulls** over HTTP: a scrape fetches `/metrics` at `scrape_interval` (15 s is the usual choice; 1 m is the built-in default) and stamps samples with the scrape time. Consequences:

* Target liveness is observable for free: the synthetic series `up{job,instance}` is 1 if the scrape succeeded. Down service = `up == 0`; no custom heartbeat needed.
* Short-lived jobs need a push gateway or an exporter at exit; pull is a poor fit for batch jobs that finish between scrapes.
* Resolution is the scrape interval: a 3-second spike is invisible at 15 s scrape for gauges (counters/histograms still *account* for it, which is another reason to prefer them).
* Storage: samples are appended to an in-memory head block with a write-ahead log, flushed into immutable 2-hour blocks, compacted over time. Compression is delta-of-delta timestamps plus XOR floats in the style of Facebook's Gorilla paper (Pelkonen et al., VLDB 2015); Prometheus documents roughly 1-2 bytes per sample. Planning formula: `disk ~= retention_seconds x samples_per_second x ~1.5 bytes`. 1 million series at 15 s is ~67k samples/s, so 15 days of retention is `1.3e6 s x 67k x 1.5 B` ~ 130 GB (approximate).
* A single Prometheus is not horizontally scalable or highly available on its own. Standard answers: run two identical replicas scraping the same targets (alert from both, dedupe in Alertmanager); shard by job/team; or use remote-write to a long-term store (Thanos, Cortex/Mimir, VictoriaMetrics). Google's internal equivalent, Monarch (Adams et al., VLDB 2020), is the extreme of that line.
* **Staleness**: when a series disappears from a target, Prometheus writes a staleness marker; otherwise an instant vector selector looks back up to 5 minutes (default) for the latest sample.

### 4.2 The exposition format and a writer

The text format (`Content-Type: text/plain; version=0.0.4`) is line-based: `# HELP`, `# TYPE`, then `name{labels} value`. Histograms are **cumulative**: each `le` bucket counts observations `<= le`, the `+Inf` bucket equals `_count`. Label values escape `\`, `"` and newline; HELP escapes `\` and newline. A correct writer matters because a malformed page fails the *whole* scrape, and you lose the signal exactly when something is odd (an error message containing a quote, say).

```rust
use std::fmt::Write;

fn esc_label(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}
fn esc_help(v: &str) -> String {
    v.replace('\\', "\\\\").replace('\n', "\\n")
}

fn labels(pairs: &[(&str, &str)], extra: Option<(&str, &str)>) -> String {
    let mut all: Vec<(&str, &str)> = pairs.to_vec();
    if let Some(e) = extra { all.push(e); }
    if all.is_empty() { return String::new(); }
    let body: Vec<String> = all.iter().map(|(k, v)| format!("{k}=\"{}\"", esc_label(v))).collect();
    format!("{{{}}}", body.join(","))
}

fn num(v: f64) -> String {
    if v == f64::INFINITY { "+Inf".into() }
    else if v == f64::NEG_INFINITY { "-Inf".into() }
    else if v.is_nan() { "NaN".into() }
    else { format!("{v}") }
}

#[derive(Default)]
pub struct Exposition { out: String }

impl Exposition {
    fn header(&mut self, name: &str, help: &str, kind: &str) {
        writeln!(self.out, "# HELP {name} {}", esc_help(help)).unwrap();
        writeln!(self.out, "# TYPE {name} {kind}").unwrap();
    }
    pub fn counter(&mut self, name: &str, help: &str, series: &[(&[(&str, &str)], f64)]) {
        self.header(name, help, "counter");
        for (l, v) in series {
            writeln!(self.out, "{name}{} {}", labels(l, None), num(*v)).unwrap();
        }
    }
    pub fn gauge(&mut self, name: &str, help: &str, l: &[(&str, &str)], v: f64) {
        self.header(name, help, "gauge");
        writeln!(self.out, "{name}{} {}", labels(l, None), num(v)).unwrap();
    }
    /// `bounds` are finite upper bounds ascending; `counts[i]` is NON-cumulative, with one extra slot for +Inf.
    pub fn histogram(&mut self, name: &str, help: &str, l: &[(&str, &str)],
                     bounds: &[f64], counts: &[u64], sum: f64) {
        assert_eq!(counts.len(), bounds.len() + 1);
        self.header(name, help, "histogram");
        let mut cum = 0u64;
        for (i, b) in bounds.iter().enumerate() {
            cum += counts[i];
            writeln!(self.out, "{name}_bucket{} {cum}", labels(l, Some(("le", &num(*b))))).unwrap();
        }
        cum += counts[bounds.len()];
        writeln!(self.out, "{name}_bucket{} {cum}", labels(l, Some(("le", "+Inf")))).unwrap();
        writeln!(self.out, "{name}_sum{} {}", labels(l, None), num(sum)).unwrap();
        writeln!(self.out, "{name}_count{} {cum}", labels(l, None)).unwrap();
    }
    pub fn finish(self) -> String { self.out }
}

fn main() {
    let mut e = Exposition::default();
    e.counter("http_requests_total", "Requests served.\nBy route and status class.",
        &[(&[("route", "/orders/:id"), ("code", "2xx")], 1027.0),
          (&[("route", "/orders/:id"), ("code", "5xx")], 3.0)]);
    e.gauge("http_in_flight_requests", "Requests currently being served.", &[], 12.0);
    e.histogram("http_request_duration_seconds", "Request latency.",
        &[("route", "/orders/:id")],
        &[0.005, 0.01, 0.025, 0.1, 0.5], &[200, 600, 180, 40, 7, 3], 41.7);
    print!("{}", e.finish());
}
```

Your lab service (Lab 2) must emit exactly this shape from any language. Check it with `curl -s localhost:PORT/metrics` and `promtool check metrics`.

### 4.3 PromQL you must be fluent in

An *instant vector* is one sample per series at a timestamp; a *range vector* (`x[5m]`) is a window of samples per series; scalars are plain numbers.

```promql
# Traffic and errors. rate() handles counter resets and extrapolates to the window edges.
sum by (route) (rate(http_requests_total[5m]))
sum(rate(http_requests_total{code="5xx"}[5m])) / sum(rate(http_requests_total[5m]))

# p99 latency per route: sum the buckets across instances FIRST, keep `le`, then take the quantile.
histogram_quantile(0.99,
  sum by (le, route) (rate(http_request_duration_seconds_bucket[5m])))

# Latency SLI as a ratio of good events: boundary at exactly 0.3 s, no interpolation.
sum(rate(http_request_duration_seconds_bucket{le="0.3"}[5m]))
  / sum(rate(http_request_duration_seconds_count[5m]))

# Saturation and forecasting.
predict_linear(node_filesystem_avail_bytes{mountpoint="/data"}[6h], 24 * 3600) < 0
max by (pod) (rate(container_cpu_cfs_throttled_periods_total[5m])
  / rate(container_cpu_cfs_periods_total[5m]))

# Absence of data is a signal.
absent(up{job="checkout"} == 1)
```

Mechanics worth knowing:

* `rate(x[5m])` needs at least two samples in the window; use a window of at least 4x the scrape interval (so one missed scrape does not blank the graph). Longer windows smooth and lag; shorter react and flap. `irate` uses the last two samples: good for zooming on a spike, bad for alerts.
* `rate` extrapolation means `increase()` can return non-integers (e.g. 9.8 for 10 events). Fine for trends; do not use it for exact accounting.
* `sum by (le)` is mandatory before `histogram_quantile`; `sum(rate(...))` that drops `le` produces nonsense.
* Never `avg()` a ratio or a quantile across instances. Compute ratio of sums.
* **Recording rules** precompute expensive expressions (`level:metric:operations` naming, e.g. `route:http_request_duration_seconds:p99_5m`). Dashboards and alerts then read cheap series. Budget: recording rules are the first thing to add when a dashboard takes seconds to load.
* **Alerting rules** have `expr`, `for` (the condition must hold continuously for that duration before firing; a pending state in between), `labels` (severity, team) and `annotations` (summary, runbook URL). `keep_firing_for` holds an alert firing after the condition clears, to damp flapping. `promtool check rules` lints, and `promtool test rules` unit-tests alerts against synthetic series: put alert tests in CI.

### 4.4 Alertmanager and Grafana

Alertmanager receives firing alerts and does *grouping* (`group_by`, default waits `group_wait` 30 s, `group_interval` 5 m, `repeat_interval` 4 h), *inhibition* (suppress "pod down" when "node down" fires) and *silences* (time-boxed mutes for maintenance), then routes by label to receivers. Grouping is what stops a 200-pod failure from sending 200 pages.

Grafana is the query/visualization layer over Prometheus, Loki, Jaeger and more. Treat it as code: provision data sources and dashboards from files (`provisioning/datasources`, `provisioning/dashboards` plus JSON in git), review dashboard changes like code, and keep a dashboard's variables (`$service`, `$env`) so one dashboard serves every service. Hand-clicked dashboards drift and die with the instance. The Compose stack in `infra/` provisions Grafana this way; your project's dashboards must be files.

---

## 5. Logging

Logs are the most flexible and the most expensive signal. At 10,000 req/s with one 1 KB log line per request: 10 MB/s, **864 GB/day**. At typical hosted ingestion prices (order of $0.1-$1 per GB; check yours) that is a monthly bill in the thousands to tens of thousands, per service.

**Structure.** Emit one JSON object per line (or logfmt), with stable field names: `ts` (RFC 3339 UTC), `level`, `msg` (a constant string, with variables as fields so messages can be grouped), `service`, `version`, `trace_id`, `span_id`, `request_id`, plus domain fields. Unstructured sentences force regexes at 3 a.m. and cannot be aggregated.

**Levels with meaning.** ERROR: an operation failed and a human may need to act or the user was affected (it should correlate with a counted error metric). WARN: degraded but handled (retry succeeded, fallback used). INFO: lifecycle and one summary per request. DEBUG: off in production by default, switchable at runtime per service or per request id. A log level that is ERROR for "user typed a bad password" teaches everyone to ignore ERROR.

**Canonical log line / wide event.** Instead of 15 scattered lines per request, accumulate fields through the request and emit *one* line at the end: route, status, duration, user tier, tenant, cache hit/miss, db query count and total db time, upstream calls and their durations, feature flags, build sha, error cause. One line is cheap to store and, with an event store, answers most debugging questions by group-by. (Stripe popularized the "canonical log line" name for this.)

**Correlation.** Generate or accept a request id at the edge, propagate it in a header, include it in every log line and in the response. With tracing, use the trace id as the correlation key (section 6).

**Sampling logs.** Keep 100% of ERROR/WARN and the wide event for slow or failing requests; sample the boring majority (e.g. 1% of 2xx under p50). Record the sample rate in each event so aggregates can be reweighted (a kept event stands for `1/rate` events). Rate-limit repetitive messages per key (log "dependency X down" once per 10 s with a count, not 10,000 times).

**PII and secrets.** Treat logs as a data store subject to the same obligations as the database (GDPR/CCPA erasure, retention limits, access control). Redact at source with an allow-list of fields, not a deny-list of patterns: never log request bodies, Authorization headers, cookies, tokens, full card numbers, or raw emails (hash or truncate). Retention should be short for verbose logs (days) and longer only for audit logs. A log pipeline that is a copy of your user table is a breach waiting to happen (module 13).

**Operational failure modes**: synchronous logging that blocks request threads when the pipe is full (use a bounded async buffer that *drops* with a counter, not blocks); disk full from unrotated files; a log-storm during an outage (retry loops logging each attempt) that overloads the log pipeline when you need it most; clock skew breaking cross-host ordering (order by trace/span, not timestamp).

---

## 6. Distributed tracing

### 6.1 Model

A **trace** is the tree (more precisely a DAG, with links) of **spans** for one request. A span has: trace id (128-bit), span id (64-bit), parent span id, name (low-cardinality: `GET /orders/:id`, not the URL), start time, duration, status, attributes (key-value), events (timestamped annotations), kind (server, client, producer, consumer, internal), and links (causal references to other spans, used when a batch consumer handles many messages). Dapper (Sigelman et al., Google technical report, 2010) established the model; Zipkin, Jaeger and OpenTelemetry follow it.

**Context propagation** is the whole trick: the caller serializes `(trace id, its span id, flags)` into a header; the callee extracts it, starts a child span with the caller's span id as parent, and injects a fresh header on its own outgoing calls. The standard is the W3C Trace Context Recommendation (2021): header `traceparent: 00-<32 hex trace-id>-<16 hex parent-id>-<2 hex flags>`, plus the vendor-specific `tracestate`. Flag bit 0 is `sampled`. Older formats you will meet: B3 (Zipkin), `uber-trace-id` (Jaeger). Propagation must also cross *asynchronous* hops: message-queue headers (Kafka record headers), job payloads, and in-process task boundaries (carry the context explicitly or via task-local storage). A single hop that drops the header orphans everything downstream into a new trace. That is the number one tracing bug, and Lab 6 has you do the propagation by hand.

```mermaid
sequenceDiagram
    participant C as Client
    participant A as Service A
    participant B as Service B
    participant D as Service C (DB layer)
    C->>A: GET /x  (no traceparent)
    Note over A: root span s1<br/>new trace T, decide sampled=1
    A->>B: traceparent: 00-T-s1-01
    Note over B: server span s2 (parent s1)
    B->>D: traceparent: 00-T-s2-01
    Note over D: server span s3 (parent s2)
    D-->>B: 200 (db 35 ms)
    B-->>A: 200
    A-->>C: 200 + trace id in response header
```

The Rust type below parses and re-emits `traceparent` the way a conforming implementation must: lowercase hex only, version `ff` invalid, all-zero ids invalid, exactly 55 bytes for version `00`, tolerant of trailing fields from future versions.

```rust
use std::fmt;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct TraceParent {
    pub trace_id: u128,
    pub parent_id: u64,
    pub flags: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError { BadLength, BadVersion, BadHex, ZeroId, BadDelimiter }

fn hex_lower(s: &str) -> Option<u128> {
    // lowercase only, per W3C Trace Context
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    u128::from_str_radix(s, 16).ok()
}

impl TraceParent {
    pub fn parse(h: &str) -> Result<Self, ParseError> {
        if !h.is_ascii() || h.len() < 55 { return Err(ParseError::BadLength); }
        let b = h.as_bytes();
        if b[2] != b'-' || b[35] != b'-' || b[52] != b'-' { return Err(ParseError::BadDelimiter); }
        let version = hex_lower(&h[0..2]).ok_or(ParseError::BadHex)? as u8;
        if version == 0xff { return Err(ParseError::BadVersion); }
        if version == 0 && h.len() != 55 { return Err(ParseError::BadLength); }
        // future versions may append "-..." fields; we must still parse the first 55 bytes
        if h.len() > 55 && b[55] != b'-' { return Err(ParseError::BadDelimiter); }
        let trace_id = hex_lower(&h[3..35]).ok_or(ParseError::BadHex)?;
        let parent_id = hex_lower(&h[36..52]).ok_or(ParseError::BadHex)? as u64;
        let flags = hex_lower(&h[53..55]).ok_or(ParseError::BadHex)? as u8;
        if trace_id == 0 || parent_id == 0 { return Err(ParseError::ZeroId); }
        Ok(Self { trace_id, parent_id, flags })
    }

    pub fn sampled(&self) -> bool { self.flags & 1 == 1 }

    /// Same trace, new span; the caller's span becomes the parent of the next hop's span.
    pub fn child(&self, new_span_id: u64) -> Self {
        Self { parent_id: new_span_id, ..*self }
    }
}

impl fmt::Display for TraceParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "00-{:032x}-{:016x}-{:02x}", self.trace_id, self.parent_id, self.flags)
    }
}

/// Tiny xorshift64* so the example needs no crates. Not cryptographic; trace ids need uniqueness, not secrecy.
struct IdGen(u64);
impl IdGen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12; self.0 ^= self.0 << 25; self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545F4914F6CDD1D)
    }
}

fn main() {
    let incoming = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let tp = TraceParent::parse(incoming).unwrap();
    assert!(tp.sampled());
    let mut ids = IdGen(0x9E3779B97F4A7C15);
    let out = tp.child(ids.next() | 1);
    println!("in : {tp}\nout: {out}");
    assert_eq!(out.trace_id, tp.trace_id);
    assert_eq!(TraceParent::parse(&out.to_string()), Ok(out));
    assert_eq!(TraceParent::parse("00-00000000000000000000000000000000-00f067aa0ba902b7-01"), Err(ParseError::ZeroId));
    assert_eq!(TraceParent::parse("ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"), Err(ParseError::BadVersion));
    assert_eq!(TraceParent::parse("00-4BF92F3577B34DA6A3CE929D0E0E4736-00f067aa0ba902b7-01"), Err(ParseError::BadHex));
    assert!(TraceParent::parse("01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra").is_ok());
    println!("all checks passed");
}
```

Rules from the spec the code encodes: a receiver that cannot parse the header starts a *new* trace (it does not fail the request); a parent id is the *caller's span* id, so each hop writes its own span id before forwarding; the sampled flag is a *recommendation* downstream services should honor, so one decision at the root yields complete traces.

### 6.2 Sampling

Storing every span is rarely affordable: 5,000 req/s x 12 spans x ~500 B = 30 MB/s = ~2.6 TB/day (approximate).

| Strategy | Decision point | Strengths | Weaknesses |
|---|---|---|---|
| **Head, probabilistic** | At the root, before the request runs (e.g. 1%); propagated in the flag | Near-zero overhead; no buffering; trivially consistent across services | Blind to rare events: a 0.1% error at 1% sampling is kept 1 time in 100,000 requests |
| **Head, rate-limited** | Per service, N traces/s | Predictable cost | Bias to quiet periods; drops bursts, exactly when interesting |
| **Tail-based** | After the trace completes, in a collector | Keep 100% of errors and slow traces plus 1% of the rest; the interesting data survives | Must buffer all spans for the decision window (e.g. 30 s: 30 MB/s x 30 s ~ 1 GB per collector at the numbers above); all spans of a trace must reach the *same* collector (route by trace id); adds latency and a stateful component that can itself overload |
| **Always-on plus aggressive retention tiers** | Store all briefly (hours), keep sampled long | Maximum debuggability | Highest cost; only for small systems |

Dapper's production deployment famously ran with uniform 1/1024 head sampling initially, which is adequate for high-volume services (the same slow path recurs thousands of times) and inadequate for rare failures. Sampling bias warning: any statistic computed from kept traces must account for the selection rule; tail-sampled traces systematically over-represent slow and failing requests, so never compute "average latency" from them. Compute aggregates from *metrics*, which are never sampled; use traces for individual explanations.

**Overhead and cardinality.** Span names must be low-cardinality (the span name is an index key). Cap attributes per span, string length, and events; batch exports asynchronously with a bounded queue and drop (and count) when full. Always propagate context even for unsampled traces, so a downstream sampling decision never needs the root.

### 6.3 What traces answer that metrics cannot

Metrics say *p99 rose*. A trace says *this request spent 1.8 s in span `inventory.reserve`, 1.7 s of which is self-time waiting on a connection pool*. Typical findings: serial calls that could be parallel; N+1 query patterns (the same child span 80 times); retries (repeated sibling spans with growing gaps); hedged requests; unexpected dependencies; a missing span (time in the parent not covered by any child, "unaccounted self-time", points to queueing, GC, or lock waits). **Exemplars** attach a sampled trace id to a histogram observation, letting Grafana jump from a latency-heatmap bucket straight to a representative slow trace (Prometheus stores them behind `--enable-feature=exemplar-storage`).

---

## 7. Profiling in production, and events

Metrics and traces localize latency to a service and a span; **profiles** say which lines. Statistical sampling profilers record a stack trace at a fixed frequency (commonly 99 Hz, chosen to avoid lockstep with 100 Hz timers) and render a **flame graph** (Gregg, "The Flame Graph", ACM Queue 2016): width is proportion of samples, so the widest frames are where time goes. Kinds: CPU (on-CPU time), heap/allocation (who holds or allocates memory), lock/mutex contention, and **off-CPU** (blocked on I/O, locks, scheduler: the profile that explains "CPU is low but latency is high"). Tools: `perf`, eBPF-based profilers, language-native profilers (pprof format), and always-on **continuous profiling** (Google-Wide Profiling, Ren et al., IEEE Micro 2010, is the origin; Parca and Pyroscope are open-source descendants). Overhead of sampled CPU profiling is typically low single-digit percent (approximate; measure), which is why it can run fleet-wide. Continuous profiles turn "what changed?" into a diff of two flame graphs, before and after a deploy.

Use order in an investigation: metrics (which service, since when) -> traces (which span) -> profile (which function) -> logs/events (which inputs).

---

## 8. SLIs, SLOs and error budgets

### 8.1 Definitions

* **SLI** (indicator): a *ratio of good events to valid events*, measured from the user's perspective. Examples: `good = HTTP responses with status < 500 and latency < 300 ms`, `valid = all requests excluding client-caused 4xx`. Ratio form (0-100%) makes SLOs comparable and budgets computable.
* **SLO** (objective): a target for the SLI over a window: "99.9% of valid requests are good, over a rolling 30 days."
* **SLA**: a contract with consequences (credits), always looser than the SLO. You operate to the SLO; the SLA is a business instrument.
* **Error budget** = `1 - SLO`: the amount of unreliability you may "spend" on launches, experiments and failures.

Choose SLIs by service type: request/response (availability, latency, quality: fraction served *non-degraded*), storage (durability, freshness, read-your-write correctness), pipeline (freshness: `now - newest_processed_event_ts`; coverage; correctness), batch (completed on time). Prefer fewer, user-centered SLIs (2-4 per service) to a long list of internal ones.

Budget arithmetic over 30 days (43,200 min):

| SLO | Budget | Allowed full downtime / 30 d |
|---|---|---|
| 99% | 1% | 7.2 h |
| 99.9% | 0.1% | 43.2 min |
| 99.95% | 0.05% | 21.6 min |
| 99.99% | 0.01% | 4.32 min |

A 99.99% SLO leaves less than five minutes: no human-in-the-loop response can meet it; it requires automated failover and progressive delivery. Each extra nine costs roughly an order of magnitude more engineering, and a service cannot be more reliable than its hard dependencies (serial dependencies multiply: three 99.9% dependencies in series cap you near 99.7%, module 10). Choose the SLO from user pain and cost, not from aspiration; if users cannot tell 99.9 from 99.99, the extra nine is waste.

**Error-budget policy** is the enforcement mechanism, agreed in advance with product: while budget remains, ship; when exhausted (or burning fast), prioritize reliability work and slow or freeze risky launches. Without a policy an SLO is a decoration.

**Windows.** Rolling windows (28 or 30 days) give smooth behaviour; calendar windows reset the budget abruptly and distort incentives (end-of-month risk taking). Request-based SLIs weight by traffic; time-based ("minutes where the service was good") are simpler but treat a 3 a.m. minute like a peak minute.

### 8.2 Burn rate

**Burn rate** = observed error ratio / allowed error ratio = `error_ratio / (1 - SLO)`. Burn 1 spends the budget exactly over the full window; burn 20 on a 30-day SLO exhausts it in 30/20 = 1.5 days. Fraction of the whole budget consumed by sustained burn `B` over a duration `T` is `B x T / window`.

Why not alert on "error ratio > 0.1% for 5 minutes"? Because it ignores *how much budget is at stake*. A 0.2% error rate for 5 minutes (burn 2) is nothing; a 0.2% error rate for a week matters. Conversely a 30% outage for 5 minutes (burn 300) must page *now*, not after a fixed `for:` of 10 minutes. Burn rate normalizes severity against budget.

**Multi-window, multi-burn-rate alerts** (Google SRE Workbook, "Alerting on SLOs") for a 30-day SLO:

| Severity | Long window | Short window | Burn threshold | Budget consumed in long window | Action |
|---|---|---|---|---|---|
| Page | 1 h | 5 min | 14.4 | 2% | Page now |
| Page | 6 h | 30 min | 6 | 5% | Page now |
| Ticket | 3 d | 6 h | 1 | 10% | Work next business day |

Both windows must exceed the threshold. The **long window** ensures significance (the incident has already cost real budget; short blips do not page). The **short window** (about 1/12 of the long) ensures the alert is *still true*: it makes the alert reset within minutes of recovery instead of staying red for the rest of the long window. Without the short window, an outage that ended 20 minutes ago keeps paging.

Worked example (SLO 99.9%, outage starts at t=0 with 2% errors, burn 20): the 1-hour average reaches 14.4 when `20 x t/1h = 14.4`, so `t = 0.72 h` = **43 minutes**; by then 20 x 0.72 h / 720 h = 2% of the budget is gone. The 5-minute window crosses 14.4 almost immediately, so detection time is set by the long window. The 6 h/6x rule fires at t = 1.8 h and would catch a slower burn (say 7%, burn 7) that the fast rule never sees. Time to exhaust the whole budget at burn 20: 36 hours. The calculator below reproduces these numbers.

```rust
/// One alert rule: fire only if BOTH the long and the short window burn faster than `threshold`.
struct Rule { name: &'static str, long_h: f64, short_h: f64, threshold: f64, page: bool }

/// Error ratio observed over a trailing window.
trait Source { fn error_ratio(&self, window_h: f64) -> f64; }

/// burn rate = observed error ratio / allowed error ratio (1 - SLO). 1.0 spends the budget exactly at period end.
fn burn_rate(error_ratio: f64, slo: f64) -> f64 { error_ratio / (1.0 - slo) }

/// Fraction of the whole period's budget consumed if `burn` is sustained for `window_h`.
fn budget_consumed(burn: f64, window_h: f64, period_h: f64) -> f64 { burn * window_h / period_h }

/// Time until the remaining budget is exhausted at the current burn.
fn hours_to_exhaustion(remaining_fraction: f64, burn: f64, period_h: f64) -> f64 {
    remaining_fraction * period_h / burn
}

fn evaluate<'a>(src: &dyn Source, slo: f64, rules: &'a [Rule]) -> Vec<&'a Rule> {
    rules.iter().filter(|r| {
        burn_rate(src.error_ratio(r.long_h), slo) >= r.threshold
            && burn_rate(src.error_ratio(r.short_h), slo) >= r.threshold
    }).collect()
}

/// Synthetic incident: a constant error ratio that started `since_h` hours ago, 0 before.
struct Outage { ratio: f64, since_h: f64 }
impl Source for Outage {
    fn error_ratio(&self, w: f64) -> f64 {
        // window averages the outage fraction (ratio) over the time it covers
        self.ratio * self.since_h.min(w) / w
    }
}

fn main() {
    let (slo, period_h) = (0.999, 30.0 * 24.0);
    let rules = [
        Rule { name: "page-fast", long_h: 1.0, short_h: 5.0 / 60.0, threshold: 14.4, page: true },
        Rule { name: "page-slow", long_h: 6.0, short_h: 0.5, threshold: 6.0, page: true },
        Rule { name: "ticket", long_h: 72.0, short_h: 6.0, threshold: 1.0, page: false },
    ];
    for r in &rules {
        println!("{:<10} burn>={:<5} consumes {:.1}% of budget in the long window",
            r.name, r.threshold, 100.0 * budget_consumed(r.threshold, r.long_h, period_h));
    }
    // 2% errors against a 99.9% SLO is burn 20.
    println!("burn(2%) = {:.1}", burn_rate(0.02, slo));
    println!("exhausts in {:.1} h", hours_to_exhaustion(1.0, 20.0, period_h));
    for since in [0.05, 0.2, 1.0, 5.0] {
        let fired: Vec<_> = evaluate(&Outage { ratio: 0.02, since_h: since }, slo, &rules)
            .iter().map(|r| format!("{}{}", r.name, if r.page { "(PAGE)" } else { "" })).collect();
        println!("outage {since:>5} h old: {fired:?}");
    }
}
```

Output (verified): the 2% outage is silent at 3 and 12 minutes, pages at 1 h (`page-fast`), and at 5 h all three rules are firing.

**Low-traffic services break the arithmetic.** At 1 request/min and SLO 99.9%, a single failed request in an hour is 1/60 = 1.67% errors = burn 16.7, above 14.4: one error pages. Options: generate steady synthetic traffic (section 12), lengthen windows, alert on error *count* in addition to ratio, or lower the page severity and rely on tickets. Conversely at very high traffic, a 0.001% error rate is statistically solid but irrelevant; the SLO threshold already encodes relevance.

Further refinements: alert per significant *customer segment* or route if a global ratio can hide a total outage for 2% of users (a 2% outage on a 99.9% SLO is burn 20 even if nothing else is wrong, so the global alert catches it; a 0.05% segment fully down is not caught, which is a policy decision); alert on *latency* SLIs with the same machinery using the "fraction slower than threshold" ratio.

---

## 9. Alert design

A page is an interrupt to a human; it must justify itself. The standard (Ewaschuk, Google SRE book ch. 6 and the Workbook): every page should be **urgent** (cannot wait for morning), **actionable** (there is something a human should do now), **novel** (not a known condition that automation should handle), and **user-visible or imminently so**.

| Principle | Do | Do not |
|---|---|---|
| Alert on **symptoms**, investigate causes | Page on "checkout success SLO burning" | Page on "CPU 85%", "pod restarted", "GC pause 200 ms" |
| Every alert has an owner and a runbook | `runbook_url` annotation, severity, team label | Alerts nobody owns |
| Page only for budget at risk | Multi-window burn rate | Static threshold on a noisy ratio with `for: 1m` |
| Cause-based alerts only for *imminent* user impact or non-recoverable states | Disk will fill in < 4 h (`predict_linear`), certificate expires in < 7 days, replication broken | Disk > 80% |
| Everything else is a ticket or a dashboard | Severity routing: page / ticket / none | Chat channel with 50 alerts a day |
| Alert on absence | `absent()`, `up == 0`, heartbeat "dead man's switch" that must keep firing | Assuming silence means health |

**Cause-based alerts have a role**: they give *lead time* the SLO alert cannot (disk full in 6 h; certificate expiry in 14 days; consumer lag growing so that the freshness SLO will break in 40 min). They route as tickets or low-urgency pages unless time-to-impact is short.

**Pager-fatigue arithmetic.** Google's SRE guidance is a cap of about 2 incidents per 12-hour on-call shift, to leave time for follow-up and postmortems. If an on-call rotation of 6 people gets 3 pages a night for 6 weeks, someone is leaving. Track: pages per shift, percentage actionable, percentage acknowledged-and-no-action, time-to-ack, night pages. Review every page in a weekly handover and delete or fix every non-actionable one. An alert that fires with nothing to do should *be a bug filed against the alert*.

**Tuning a threshold** is a precision/recall exercise: *detection time* (how fast a real incident pages), *precision* (fraction of pages that were real), *recall* (fraction of real incidents that paged), *reset time*. Burn-rate windows trade these explicitly; Lab 5 has you replay an outage and a small blip with `sdm` and measure all four.

**Test your alerts.** Unit-test rules with `promtool test rules` (synthetic series in, expected firings out); run a chaos drill (inject a failure and confirm the page *and* its runbook); and monitor the pipeline itself (a constantly-firing `Watchdog` alert that an external service expects, so you learn if Alertmanager or the Prometheus-to-pager path dies).

```mermaid
flowchart TD
    SYM["Symptom alert (SLO burn)<br/>pages on-call"] --> TRIAGE{"User impact<br/>confirmed?"}
    TRIAGE -- no --> SILENCE["Fix/tune alert, note in handover"]
    TRIAGE -- yes --> SEV["Declare severity,<br/>open incident channel"]
    SEV --> MIT["MITIGATE first:<br/>rollback, flag off, failover, shed load, scale"]
    MIT --> OK{"Burn recovered?"}
    OK -- no --> DIAG["Diagnose with dashboards,<br/>traces, logs (parallel, assigned)"]
    DIAG --> MIT
    OK -- yes --> MON["Monitor, communicate,<br/>stand down"]
    MON --> PM["Blameless postmortem,<br/>action items with owners"]
```

---

## 10. Dashboards that answer questions

A dashboard is a *question list*, not a data dump. Before adding a panel write the question it answers and the decision it informs. Three tiers:

1. **Service overview (the on-call landing page).** Top row: SLO status, remaining budget, current burn rate (1 h and 6 h). Then RED: request rate, error ratio by class, latency p50/p90/p99 from aggregated histograms, plus a **latency heatmap** (a histogram over time shows bimodality and slow tails that a percentile line hides). Then *dependencies as seen from this service* (calls/s, errors, latency per downstream). Then USE for the service's own resources. Deploy and config-change **annotations** on every time-series panel.
2. **Resource dashboards** (USE per host/pod/database/queue): utilization *and* saturation *and* errors, side by side.
3. **Drill-down / debug** views parameterized by variables (`$service`, `$route`, `$version`), linked from overview panels, ending in trace and log queries filtered to the same time range and labels.

Design rules: same time range and aligned axes across panels; units on axes; log scales for latency; show *thresholds* (SLO line) on the graph; at most ~12-20 panels per dashboard; plot the **ratio of sums**, not an average of per-instance ratios; one color per meaning across all dashboards; every alert links to a dashboard, and every dashboard panel that matters links to a runbook. Dashboards-as-code (JSON or a generator such as Jsonnet/Grafonnet kept in git, provisioned on startup) make them reviewable, reproducible and restorable. Kill dashboards nobody opened in 90 days (Grafana usage stats show it).

Test of a good dashboard: a new on-call engineer, shown only the overview for 60 seconds during a synthetic incident, can say whether users are affected, since when, and which of {this service, a dependency, a resource, a deploy} to look at next.

---

## 11. Capacity monitoring and saturation

Module 02 showed that latency is a hockey stick in utilization: for an M/M/1 queue mean sojourn is `S/(1-rho)`, which is 2x service time at 50%, 5x at 80%, 10x at 90%. Therefore monitor *saturation*, which leads utilization-driven pain, not only utilization.

| Resource | Utilization | Saturation (leading) | Errors |
|---|---|---|---|
| CPU | busy fraction per core | run-queue length / load per core; **cgroup throttling** (`cpu_cfs_throttled` ratio) | machine checks |
| Memory | working set / limit | page-fault and swap rates; GC time fraction; **OOM kills** | allocation failures |
| Disk | `%util`, bytes used | queue depth, `await`; space-exhaustion ETA (`predict_linear`) | I/O errors |
| Network | bandwidth / link | drops, retransmits, listen-queue overflows (`accept` backlog) | resets, timeouts |
| Thread/worker pool | busy workers / size | **queue wait time**, rejected tasks | exceptions |
| DB connection pool | in use / max | *wait time for a connection* (the real signal), waiters count | acquire timeouts |
| Message queue | n/a | **consumer lag** (messages and seconds), oldest-message age | dead-letter count |
| Database | CPU, IOPS, locks | replication lag, lock waits, dead tuples/bloat, long transactions | deadlocks, failed commits |

Practices: (a) alert on a *forecast* (`predict_linear`, or "days of headroom" at current growth) with a ticket-level lead time; (b) track peak (not average) utilization and **headroom at peak**, and know your N+1 headroom (can you lose one node/zone at peak?); (c) record load-test results as a **capacity model** (the knee RPS per instance at which p99 breaks SLO) and compare with production peak per instance as a ratio; (d) saturation of a *dependency* is visible in your own client metrics (pool wait, timeouts, in-flight) before it is visible in theirs; (e) consumer lag in *seconds* (oldest unprocessed age) is the SLI; lag in messages depends on throughput.

---

## 12. Deployment, synthetic, data-quality and cost observability

### 12.1 Deployment observability

Most incidents follow a change. Make changes first-class data: export `build_info{version, git_sha} 1` as a gauge per instance; emit deploy and feature-flag events as dashboard annotations and as event-store records; label RED metrics with `version` *only* during rollouts (bounded set: stable and canary) or join on `build_info`. **Canary analysis**: send 1-5% to the new version, compare canary vs baseline on error ratio, latency quantiles and saturation over a fixed window (minutes to an hour), with statistical tolerance, and auto-rollback on regression (Kayenta and Argo Rollouts exist for this; the mechanism matters more than the tool). Minimum canary duration must exceed the time for your SLI to be statistically meaningful at canary traffic: at 1% of 100 req/s you see 1 req/s, and detecting a 1% error-rate change takes thousands of requests, so many minutes. Rule: **the first mitigation for a regression within hours of a deploy is rollback**, made safe by backward-compatible schema changes (module 03/05) and feature flags.

### 12.2 Synthetic monitoring

Synthetic probes (blackbox exporter, scripted journeys) test the *whole path* (DNS, TLS, LB, app, DB) from *outside* at fixed rate. Strengths: detect total outages when real traffic is zero (night, new region), provide a steady-rate SLI for low-traffic services, test critical journeys (login, add to cart, checkout in a test tenant), and verify certificate expiry. Weaknesses: they cover only the paths you scripted; a probe that hits a cached or static route reports health for a broken backend; they can pollute business data if not isolated. Probe from at least 2-3 locations and require agreement before paging, so one probe's network problem is not an incident.

### 12.3 Data quality monitoring

Pipelines and databases fail silently: the service is up and the numbers are wrong. SLIs for data: **freshness** (`now - max(event_time)` per table or topic), **volume** (rows per interval versus a seasonal baseline; `sdm gen metrics` produces seasonal series for practicing this), **completeness** (null/missing rate of required fields), **schema/constraint conformance** (rejected-row count), **distribution drift** (mean/percentile/cardinality of key columns vs trailing baseline), **uniqueness and referential integrity**, and **reconciliation** (source count and checksum equals sink count and checksum; `sdm util checksum` is an order-independent version). Freshness and volume alerts are the highest value-for-effort. Compare against a same-hour-last-week baseline, not a fixed number, or you page every Sunday.

### 12.4 Cost observability

Telemetry commonly costs 10-30% of an infrastructure bill when unmanaged (approximate; varies widely). Cost = f(metrics series, log bytes, spans kept, retention). Levers:

| Signal | Biggest cost driver | Controls |
|---|---|---|
| Metrics | Active series (cardinality); scrape interval | Label review, `sample_limit`, drop unused metrics at scrape (`metric_relabel_configs`), 30 s instead of 15 s for non-critical, recording rules plus downsampled long-term storage |
| Logs | Bytes ingested | Levels, sampling, drop health-check noise, structured fields not duplicated text, short retention for DEBUG, cold object storage tier |
| Traces | Spans kept | Tail sampling, attribute caps, per-service budgets |
| All | Retention x volume | Tiering: raw days, rollups months |

Treat telemetry like any other product with a **budget per team** and a dashboard of series count and bytes per service. Measure *value*: for each metric ask which alert or dashboard uses it; unused high-cardinality metrics are deletion candidates. Cost is an operational SLO: a monitoring stack that is over-budget gets throttled, and the throttle always bites during incidents.

---

## 13. Debugging with data

Debugging is **bisection over dimensions**. Given "latency is up", the data answers one question per step, each halving the search space. Order and what each step rules out:

1. **When?** Find the exact onset on a fine time scale (1 min). Overlay deploy, config, flag, traffic and dependency annotations. A step change aligned with a deploy is a change problem; a ramp aligned with traffic is a capacity problem; a periodic spike is a cron job, GC, or a compaction; a slow drift is a leak or growth in data size.
2. **How bad and for whom?** Is it all percentiles or only the tail? A **shifted** distribution (all requests slower) suggests a shared slow component or CPU; a **new mode** (bimodal heatmap: most fast, some at exactly 1.0 s or 5.0 s) suggests a timeout, retry, or a cache miss/slow-path with a constant. Constant-valued modes are fingerprints: ~1 s is a TCP SYN retransmission (the initial RTO on modern Linux; 3 s on old kernels); ~200 ms is Linux's minimum retransmission timeout (a lost packet); ~40 ms is the classic Nagle plus delayed-ACK stall; ~5 s is a common default DNS-resolver or client timeout.
3. **Which slice?** Group by route, method, status, version, instance/pod, zone, tenant, customer tier. If one value of one label carries all the excess (one pod, one version, one route), you have bisected the fleet. If it is uniform across all slices, the cause is *shared*: a dependency, the database, the network, or a global config.
4. **Which dependency or resource?** Compare the service's own latency with the latency of each outgoing call (client-side histograms, or trace spans). Compute the **self-time** of the slowest spans. Time that no child accounts for means queueing, locks, GC or CPU in this service: switch to USE and profiles.
5. **Compare slow vs fast traces.** Pull ~20 slow and ~20 fast traces for the same route and diff: which span differs, what attribute (cache.hit=false, db.rows=10000, retries=3) separates them. This is the quantitative form of "what is different about the bad requests?"
6. **Form a falsifiable hypothesis and test it**: "if it is the new index-less query, then p99 of span `db.orders.search` rose 10x after 14:02 and only for version 2.7; its rows-examined attribute is ~100x higher." Then check. Do not stack hypotheses; test one at a time and note what each result rules out.
7. **Verify the fix by the same instrument** that detected the problem.

Worked bisection (what Lab 8 does with a seeded regression): p99 jumps from 180 ms to 420 ms at 10:14. Deploy annotation at 10:12 for `orders` v2.7 (canary at 10:12, full at 10:14). Heatmap shows a new mode near 250 ms added, median unchanged: a *subset* of requests got ~240 ms slower. Group by route: only `POST /orders` (22% of traffic) is slow; by `version`: only v2.7. Slow traces: the extra time is a `inventory.check` span, 230-260 ms, a serial call that was previously in-process-cached. Diff of the span attribute: `cache.hit=false` on all slow traces. Cause: v2.7 changed the cache key, collapsing the hit ratio to ~0 for that call. Mitigation: roll back (minutes); fix forward later. Note that the whole diagnosis used only metrics, traces and annotations, no SSH.

Anti-pattern: staring at CPU graphs. Start from the *user-visible symptom* and let the data pick the resource.

---

## 14. Incident response, postmortems, runbooks, readiness

### 14.1 Roles and process

An incident is a coordination problem before it is a technical one. Roles (from the Incident Command System, as adapted in the SRE book, ch. 14, "Managing Incidents"):

| Role | Responsibility | Anti-role |
|---|---|---|
| **Incident Commander (IC)** | Owns the incident: assigns roles and tasks, decides, keeps a single narrative; does *not* debug | The IC who dives into logs |
| **Operations lead** | Hands on keyboard: executes mitigation, runs commands; the only one who changes production | Five people changing things concurrently |
| **Communications lead** | Status page, stakeholder updates on a fixed cadence (every 30 min even if "no change") | Engineers answering executives in the debug channel |
| **Scribe** | Timestamped timeline of observations, hypotheses, actions | Reconstructing from memory afterward |

For small teams one person can hold two roles, but the IC and Ops lead must be separate people once it is more than a trivial fix.

Severity (an example policy; define yours in advance): **SEV1** critical user-facing outage or data loss, SLO burn >= 14.4, all hands, exec notified, update every 30 min; **SEV2** major degradation or partial outage, page on-call, update hourly; **SEV3** minor, ticket, business hours; **SEV4** cosmetic. Severity is declared by impact, not by cause, and can be raised or lowered. Declaring early is free; the cost of over-declaring is lower than under-declaring.

**Mitigate before you diagnose.** The goal of the first minutes is to *stop the user pain*, not to understand it. Ordered by speed and safety: roll back the last change; turn off a feature flag; fail over (region, replica, dependency to a fallback); shed load or enable degraded mode (module 10); scale out or add capacity; restart (hides the evidence, so capture a heap dump, goroutine/thread dump or profile first if it takes seconds). Understanding can continue afterward, from the data you retained. Nearly all large outages have a "we could have rolled back at minute 8" in the timeline.

**Metrics of response.** TTD (time to detect: from onset to alert), TTA (to acknowledge), TTM (to mitigate), TTR (to resolve). Averages of incident durations are poor targets (durations are heavy-tailed; the mean is dominated by one outlier). Track the distribution, and above all TTD and TTM, which you can improve with burn-rate alerting, rollbacks, and runbooks.

### 14.2 Blameless postmortems

The purpose is learning that changes the system, so engineers must be safe to report what actually happened (Allspaw, "Blameless PostMortems and a Just Culture", Etsy, 2012; Google SRE book ch. 15). "Human error" is a starting point, never a root cause: ask why the system made the error easy and the detection slow. Complex systems fail through several co-occurring latent faults (Cook, "How Complex Systems Fail", 1998), so look for *contributing factors*, not a single culprit.

Template: summary; impact (users, duration, SLO budget burned, revenue if known); detection (how, how fast, what *should* have caught it); timeline in UTC with the evidence behind each step; **contributing factors** (technical and process; use "five whys" as a prompt but expect a graph, not a chain); what went well; what went badly; where we got lucky; **action items** each with an owner, a priority, a due date and a tracked ticket, classified as *detect*, *mitigate* or *prevent*; and lessons. Quality check: would someone who was not there understand *why each decision made sense at the time*? Review within about 5 business days, publish widely, and follow action items to closure (an unclosed action-item backlog is the failure most organizations have).

### 14.3 Runbooks

One runbook per alert, linked from the alert's annotation. Content: what the alert means in user terms; **first 5 minutes** (confirm impact: which dashboard and query; mitigations in order of preference with exact commands and expected result; how to verify recovery); escalation (who, when); dependencies and known failure signatures; links to dashboards, recent changes view. Write for a tired engineer who does not know this service. Rot control: every runbook is exercised in a game day or drill at least twice a year, and every incident that needed knowledge missing from the runbook produces an update. The best runbook step is an automation: a script that does it, with a dry-run flag. If a runbook is "restart the service" five times in a quarter, the action item is to fix the cause or automate the restart, not to improve the doc.

### 14.4 Operational readiness review (ORR)

Before launch (and annually after), a production-readiness checklist (Google SRE book ch. 32 describes the production readiness review). Gate questions:

* **Telemetry**: RED metrics, dependency metrics, structured logs with correlation, tracing propagation; dashboards-as-code present.
* **SLOs**: SLIs defined, SLO agreed, burn-rate alerts with runbooks, error-budget policy signed.
* **Capacity**: load-tested to 2x expected peak; knee measured; N+1 headroom; autoscaling or a manual scaling procedure verified; quotas known.
* **Failure**: timeouts, retries with budgets, and breakers on every dependency; degraded mode defined; backups restored *in a drill* with measured RTO and RPO; single points of failure listed.
* **Change**: canary and automatic rollback; migrations reversible; flags for risky features; deploy frequency and failure rate known.
* **Humans**: on-call rotation staffed (at least 5-6 people for a sustainable 24/7 rotation of one week in six; fewer if follow-the-sun), escalation path, runbooks, a game day completed.
* **Security and data**: threat model, secrets handling, PII in telemetry reviewed, retention defined.

The ORR is a conversation that finds gaps, and "not ready" is an acceptable outcome that costs less than the first outage.

### 14.5 Game days

Practice what you plan to do: inject a realistic failure (a dependency slowed 10x, a zone loss, a bad deploy, a full disk), and observe whether the alerts fire, the runbook works, and the team follows roles. The project in this module ends with one: failure injection is scripted in the `sdm proxy` and `sdm backend` admin APIs (`POST /faults`, `POST /__admin/config`), and you must diagnose it from telemetry only.

---

## 15. Failure modes of the observability stack itself

| Failure | Presents as | Cause | Mitigation |
|---|---|---|---|
| Cardinality explosion | Prometheus OOM, slow queries, scrape timeouts, bill spike | Unbounded label (user/path/error text) | Label review in CI; `sample_limit`; TSDB status page; relabel-drop |
| Silent scrape failure | Flat lines, alerts that never fire | Target down, auth change, `up` not alerted | Alert on `up == 0` and `absent()`; Watchdog alert |
| Alert never fires | Outage with no page | Wrong label match, `rate` on a series that never existed (not pre-registered), expression uses a renamed metric | `promtool test rules`; chaos drill each alert; pre-register series |
| Alert flapping | Repeated fire/resolve | Threshold on a noisy signal, `for` too short | Multi-window burn rate; `for`; `keep_firing_for`; hysteresis |
| Monitoring down with the system | Blind during incident | Same cluster, same network, same dependency | Run monitoring outside the failure domain; external synthetic probes; a second Prometheus |
| Broken trace propagation | Traces cut into fragments; orphan spans | Header dropped by a proxy, async hop, queue | Propagation tests; "orphan span ratio" metric |
| Clock skew | Child spans start before parents; log ordering inconsistent | NTP drift | Time sync monitoring; order by causality (parent/child), not wall clock |
| Telemetry overloads the app | Latency rises when logging/tracing is on | Synchronous exporters, unbounded queues | Async bounded buffers that drop and count; load test with telemetry on |
| Metrics lie | Dashboard disagrees with reality | Averaged percentiles, `rate` over too-short window, counter reset handling, wrong aggregation across replicas | Review queries; reconcile with load generator numbers |
| Sampling blind spot | "No traces for the failure" | 1% head sampling on a rare error | Tail sampling for errors; always keep error traces |

Reconcile your telemetry against ground truth in Lab 2: the request count and latency percentiles your service reports must match `sdm load`'s report within a few percent. If they do not, your instrumentation (not the service) is wrong. A standing rule: *test the monitoring like you test the system*.

---

## 16. Labs map

`labs.md` is written to this numbering; the project builds on all of them.

| Lab | Theme | Key measurement |
|---|---|---|
| 1 | Bring up `observability.yml` (Prometheus 9090, Grafana 3000, Jaeger 16686); verify targets and provisioning | `up` for all targets; first PromQL queries |
| 2 | Instrument any service: `/metrics` in Prometheus text format with RED metrics; reconcile with `sdm load` | Reported rate and p99 within a few percent of the load generator |
| 3 | Build dashboards-as-code: overview, heatmap, dependency panels, deploy annotations | 60-second on-call comprehension test |
| 4 | Define SLIs and SLOs; implement multi-window burn-rate alerts and unit-test them with `promtool` | Detection time vs burn rate matches the table in section 8.2 |
| 5 | `sdm load` with injected faults (`sdm proxy`, `sdm backend` admin API); watch alerts fire; tune thresholds to avoid false positives | Detection time, precision, recall, reset time |
| 6 | Trace a 3-hop chain in Jaeger, propagating `traceparent` manually in any language; break propagation on one hop | One connected trace; orphan trace when broken |
| 7 | Cardinality explosion experiment: add an unbounded label, observe Prometheus memory and series count, then fix | Series count and RSS growth vs formula in section 3.3 |
| 8 | Find a seeded latency regression using only dashboards and traces | Correct slice, span, cause; time-to-diagnosis |

---

## 17. Day-by-day plan (7 days, 1.5-3 h each)

| Day | Read | Do | Output |
|---|---|---|---|
| 1 | Sections 1-3 (monitoring vs observability, metrics, cardinality, RED/USE, histograms) | Run and modify the Rust histogram (change `alpha`, add a third replica). `drills.md` section on percentiles and cardinality arithmetic. Lab 1 | Stack up; written explanation of why the mean of p99s is wrong with your own numbers |
| 2 | Section 4 (Prometheus, exposition, PromQL, Grafana) | Run the exposition writer; compare its output with `promtool check metrics`. Lab 2 (instrument), Lab 3 (dashboards) | Service exposes RED metrics reconciled with `sdm load`; first dashboard JSON in git |
| 3 | Sections 8-9 (SLOs, burn rates, alert design) | Run the burn-rate calculator; derive thresholds for a 99.5% and a 99.99% SLO. Lab 4. Start `project.md` milestone 1 (SLIs and SLOs for the chosen system) | SLO document; burn alerts passing `promtool test rules` |
| 4 | Section 5 (logging), section 11-12 (saturation, deploy, synthetic, data quality, cost) | Lab 5: faults and alert tuning; add structured logs with trace/request ids. Lab 7 (cardinality) | Table of detection time, false positives, resets for two threshold choices; cardinality report |
| 5 | Sections 6-7 (tracing, sampling, profiling) | Run the `traceparent` type; Lab 6 (3-hop chain, break and fix propagation); capture one CPU profile of your service under `sdm load` | Connected trace screenshot or exported JSON; flame graph with the top 3 frames named |
| 6 | Sections 13-14 (debugging, incidents, postmortems, runbooks) | Lab 8 (seeded regression). `project.md` milestones 2-3: dashboards, alerts and one runbook per alert | Written bisection log; runbooks linked from alert annotations |
| 7 | Sections 14.4-15, 18 | Project game day against the failure script, diagnose from telemetry only, then write the blameless postmortem. Finish `drills.md` and `review.md` | Postmortem; design doc (`templates/design-doc.md`) sections for observability and capacity |

---

## 18. Anti-patterns and interview traps

* **Averaging percentiles** (or ratios) across instances or windows. Sum the buckets, then compute.
* **Dashboards of causes with no symptom**: forty CPU graphs and no success-rate panel.
* **Alerting on causes** (CPU, restarts, GC) and paging on things that self-heal.
* **Unbounded labels**; "just add the user id to the metric".
* **No pre-registered series** so `rate()` is empty until the first error; the first error then pages... or never does.
* **SLO set at 100% or at whatever the service currently achieves**; no error-budget policy; SLO nobody agreed to.
* **Measuring only from inside the process**: a hung process reports nothing, and server-side timing misses the accept queue.
* **Head-sampling rare errors at 1%** and then wondering why the failure has no trace.
* **Logging PII and request bodies** "for debugging".
* **Debugging before mitigating**, or restarting without capturing evidence.
* **Heroics culture**: one expert who knows everything; no runbooks; unbounded paging.
* **Postmortems that name a person** or end with "be more careful".
* **Monitoring in the failure domain** of what it monitors.
* **Treating MTTR as a KPI** (heavy-tailed; invites gaming).

Interview traps: "How would you monitor X?" is answered by *users, SLIs, SLOs and symptoms first*, then RED/USE, then alerts with burn rate, then tracing for diagnosis, then cost and cardinality, not by a list of tools. "Why not alert on CPU > 80%?" Because it is a cause, not a symptom; it fires without user impact and misses impact without high CPU. "p99 per pod averaged across the fleet?" Wrong; merge histograms. "Metrics vs logs vs traces?" Cost model and question each answers, plus correlation. "How do you choose an SLO?" From user tolerance, dependency ceilings, and cost of each nine, then negotiate an error-budget policy.

---

## 19. Further reading

* Beyer, Jones, Petoff, Murphy (eds.), *Site Reliability Engineering* (O'Reilly/Google, 2016): ch. 4 (SLOs), 6 (Monitoring Distributed Systems), 11 (Being On-Call), 12 (Effective Troubleshooting), 14 (Managing Incidents), 15 (Postmortem Culture), 32 (Evolving SRE Engagement Model).
* Beyer, Murphy, Rensin, Kawahara, Thorne (eds.), *The Site Reliability Workbook* (O'Reilly/Google, 2018): "Implementing SLOs" and "Alerting on SLOs" (the multi-window multi-burn-rate method).
* Majors, Fong-Jones, Miranda, *Observability Engineering* (O'Reilly, 2022).
* Hidalgo, *Implementing Service Level Objectives* (O'Reilly, 2020).
* Brazil, *Prometheus: Up & Running* (O'Reilly, 2018).
* Sridharan, *Distributed Systems Observability* (O'Reilly, 2018).
* Gregg, *Systems Performance*, 2nd ed. (Addison-Wesley, 2020): USE method, off-CPU analysis, flame graphs.
* Nygard, *Release It!*, 2nd ed. (Pragmatic, 2018).
* Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): reliability and monitoring context.
* Allspaw, Hammond, "Blameless PostMortems and a Just Culture" (Etsy Code as Craft, 2012); Cook, "How Complex Systems Fail" (1998); Dekker, *The Field Guide to Understanding 'Human Error'*.
* Sigelman et al., "Dapper, a Large-Scale Distributed Systems Tracing Infrastructure" (Google technical report, 2010).
* Pelkonen et al., "Gorilla: A Fast, Scalable, In-Memory Time Series Database" (VLDB 2015).
* Adams et al., "Monarch: Google's Planet-Scale In-Memory Time Series Database" (VLDB 2020).
* Dean, Barroso, "The Tail at Scale" (CACM, 2013).
* Ren et al., "Google-Wide Profiling: A Continuous Profiling Infrastructure for Data Centers" (IEEE Micro, 2010); Gregg, "The Flame Graph" (ACM Queue, 2016).
* Kaldor et al., "Canopy: An End-to-End Performance Tracing and Analysis System" (SOSP 2017); Mace, Roelke, Fonseca, "Pivot Tracing" (SOSP 2015).
* Bronson et al., "Metastable Failures in Distributed Systems" (HotOS 2021).
* W3C Recommendation, "Trace Context" (2021); OpenTelemetry specification; Prometheus documentation (data model, histograms and summaries, alerting rules, Alertmanager); OpenMetrics specification.
* Allspaw, *The Art of Capacity Planning* (O'Reilly, 2008).
