# Module 10: Reliability and Failure Handling

> Prerequisites: modules 01 (networking), 02 (queueing and load testing), 05 (replication and consistency). You will use `sdm backend`, `sdm proxy`, `sdm load http` and `sdm sim queue` heavily. Companion files: `labs.md`, `project.md`, `drills.md`, `review.md`.

## 1. Why this matters

Almost every large outage has the same shape. A small, local, often boring fault (a slow disk, a bad config push, a cache restart, a 40-second network partition) is amplified by the system's own reactions: clients retry, queues fill, thread pools exhaust, health checks eject healthy nodes, caches go cold, and the remaining capacity is crushed by the load shifted onto it. The trigger is rarely the cause of the length of the outage. The amplification is.

A few cases you should know by name (all public post-incident material):

* **Amazon S3, 28 Feb 2017.** An operator ran a playbook command with a mistyped input and removed more capacity than intended from S3 subsystems in us-east-1. The index and placement subsystems then needed a full restart, and that restart took far longer than anyone had exercised because the fleet had grown. Lessons: blast-radius limits on operator tools, and restart paths that are never tested rot.
* **Knight Capital, 1 Aug 2012.** A deployment reached 7 of 8 servers; the eighth ran old code which interpreted a repurposed flag as an instruction to run a long-dead order-routing routine. Roughly USD 440 million was lost in about 45 minutes. Lessons: deployment verification, never reuse flags, kill switches.
* **Cloudflare, 2 Jul 2019.** A WAF rule containing a regular expression with catastrophic backtracking was deployed globally in one step; CPU saturated on edge machines worldwide. Lessons: staged rollout of configuration is as important as staged rollout of code; CPU-bound work needs bounds.
* **Facebook, 4 Oct 2021.** A backbone maintenance command withdrew the network's connectivity; the DNS servers, designed to withdraw their BGP advertisements when they could not reach the data centers, did exactly that, and internal tooling and badge access that depended on the same network were unreachable. Lessons: a health check that fires on a shared dependency removes everything at once; recovery tooling must not depend on the thing that is broken.
* **GitLab, 31 Jan 2017.** An engineer removed the wrong data directory on the primary while fixing replication. Of five backup mechanisms, none produced a usable restore; roughly six hours of data were lost. Lesson: a backup you have not restored is a hope.

This module is about the mechanisms that bound these amplifications, and about the discipline (budgets, drills, postmortems) that keeps them working. By the end you should be able to: do availability arithmetic and know when it lies; place timeouts, retries, breakers and bulkheads with numbers rather than folklore; predict and reproduce a metastable failure; choose a DR tier from RPO/RTO; design a chaos experiment with a falsifiable hypothesis; and write a postmortem that finds contributing factors rather than a culprit.

## 2. Mental model: reliability is bounded damage

Three ideas organize everything below.

1. **Faults are inevitable; failures are what users see.** A fault is a component deviating from spec. A failure is the system deviating from its spec. Fault tolerance is the engineering that stops faults becoming failures.
2. **Every resource is finite and every wait is a queue.** Threads, connections, file descriptors, memory, CPU, rate limits, and the patience of the client. When a dependency slows, work does not disappear; it accumulates in some queue. Reliability design is choosing *which* queue it accumulates in, how big it is allowed to get, and what is dropped when it is full.
3. **The unit of design is the blast radius.** You cannot make faults rare enough. You can make their impact small: per-customer, per-cell, per-AZ, per-request.

```mermaid
flowchart LR
  F[Fault: slow dependency, crash, bad deploy] --> D{Contained?}
  D -- "timeouts, breakers, bulkheads, shedding" --> L[Local degradation: some requests fail fast]
  D -- "no" --> A[Amplification: retries, queue growth, thread exhaustion, cache cold]
  A --> C[Cascade: callers and neighbors fail]
  C --> M[Metastable state: outage persists after trigger is gone]
```

The defences fall into layers, from inside the process outward. A request that gets through all of them is the exception, not the rule:

| Layer | Mechanism | Question it answers |
|---|---|---|
| Per call | timeout, deadline | How long may I wait? |
| Per call | retry with budget, hedge | Is it worth trying again, and who pays? |
| Per dependency | circuit breaker, bulkhead | Should I even attempt it; how much of me may it consume? |
| Per service | admission control, load shedding | How much work do I accept? |
| Per request | fallback, degradation | What can I return instead of an error? |
| Per fleet | redundancy, health checking, cells | Who takes over; how far does a bad actor spread? |
| Per region | multi-AZ/region, DR | What survives losing a building, a city? |
| Per change | canary, flags, migrations | How do I stop *myself* causing the outage? |
| Per organization | chaos, game days, postmortems | How do I find weaknesses before users do? |

## 3. Availability arithmetic

### 3.1 Nines

Availability = uptime / total time, or for request-driven systems, good requests / valid requests. Downtime allowed per period (exact for 30-day month, approximate for year):

| SLO | per 30 days | per year (approx) |
|---|---|---|
| 99% | 7.2 h | 3.65 days |
| 99.9% | 43.2 min | 8.77 h |
| 99.95% | 21.6 min | 4.4 h |
| 99.99% | 4.32 min | 52.6 min |
| 99.999% | 26 s | 5.26 min |

At 99.99% a single human-mediated recovery (page, ack, diagnose, rollback) already consumes the monthly budget. That is the real content of the number: **above roughly 99.9% you can no longer rely on a human in the recovery path**; recovery must be automatic (failover, breakers, rollback automation).

Time-based availability hides partial failures (50% of requests failing for 10 minutes counts as zero or ten minutes depending on definition). Prefer **request-based SLIs**: `good / valid`, measured at the edge users hit, with latency as part of "good" (for example, a response within 300 ms).

### 3.2 Serial and parallel composition

If a request needs components in series and they fail independently:

`A_serial = a1 * a2 * ... * an`

Five hard dependencies at 99.9% each yield 0.999^5 = 99.5%: 3.6 h per month. Add your own service at 99.99% and four hard dependencies at 99.95%: 0.9999 * 0.9995^4 = 0.9979 (about 91 minutes/month). **Your availability is at most that of your weakest hard dependency, and usually worse by the product.** Practical consequences: reduce the number of *hard* dependencies in the request path, and convert hard into soft (fallback, cache, async) wherever business logic permits.

For redundant components in parallel, where any one suffices:

`A_parallel = 1 - (1-a)^n`

Two 99% replicas: 1 - 0.01^2 = 99.99%. Three: 99.9999%. This is the arithmetic everybody quotes, and it comes with four caveats that matter more than the formula:

1. **Independence is the assumption, and correlation is the reality.** Same bug, same deploy, same rack, same config, same dependency, same expired certificate. If a fraction `c` of failures is common-mode, the floor is roughly `1 - c(1-a)`; with c = 0.2 and a = 99%, two replicas give about 99.8%, not 99.99%.
2. **Failover is not instantaneous or perfect.** If detecting and switching takes 30 s per incident and incidents occur 4 times a month, that is 2 minutes, which is 0.005% (about 99.995% ceiling). Switchover itself can fail (untested standby, stale config).
3. **Capacity.** Parallel only helps if the survivors can carry the load. With N equal replicas at utilization u, surviving k failures requires `u * N / (N-k) <= 1`. Three AZs means each runs at most 66.7% utilization to tolerate losing one (N-1)/N. Many "redundant" systems are redundant at 10% load and collapse at 80%.
4. **Shared fate in the control plane.** Data planes tolerate failure; the thing that reconfigures them often does not.

### 3.3 SLIs, SLOs, SLAs, and error budgets

* SLI: a measured ratio (good/valid events). SLO: the internal target for the SLI over a window (typically 28 or 30 days rolling). SLA: a contractual promise with penalties, deliberately looser than the SLO.
* **Error budget** = 1 - SLO. A 99.9% SLO over 30 days with 10 million requests leaves 10,000 failures.
* **Burn rate** = observed error ratio / (1 - SLO). Burn rate 1 exhausts the budget exactly at window end. The multi-window, multi-burn-rate alerting pattern from the Google SRE Workbook pages on, for example, 14.4x over 1 hour (consumes 2% of a 30-day budget; 14.4 * 1 h / 720 h) and 6x over 6 hours (5%), with a shorter confirming window (about 1/12 of the long window) so the alert resets quickly; and ticket-level alerts for 1x over 3 days (10%).
* **Error budget policy** is what gives the number force: for example, if the budget is exhausted, feature launches freeze and the team works on reliability until it recovers. Without a stated consequence the SLO is decoration.
* Composite SLO for a service with hard dependencies must be set below the product in 3.2, unless you add redundancy or fallbacks. A frequent staff-level observation: an SLO tighter than the sum of your dependencies' SLOs is a commitment to *mask* their failures, which has a concrete design cost (caches, fallbacks, redundancy) you should name.

Also notice that an SLO that you always meet far exceeds user expectations has a cost: users come to depend on it (Hyrum's law applied to reliability), and the dependents stop building fallbacks. Google's Chubby team famously introduced planned outages to prevent over-reliance on its availability (documented in the SRE book).

## 4. A failure taxonomy

Knowing which kind of failure you face determines the right mechanism.

| Class | Description | Typical presentation | Primary defences |
|---|---|---|---|
| Crash-stop | Process dies and stays dead | Connection refused/reset, health check fails | Redundancy, restarts, failover |
| Crash-recovery | Dies, restarts, loses volatile state | Brief errors; cold caches; replays | Durable state, idempotent replays, slow-start |
| Omission | Messages or responses lost | Timeouts with no error | Timeouts, retries with idempotency |
| Timing / slow (fail-slow) | Correct but late | p99 up, queues grow, thread pools fill | Deadlines, bulkheads, hedging, shedding |
| Partial / gray | Some requests, users, or paths fail; health checks pass | Error rate 1-10%, one AZ or one shard | Deep observability, outlier detection, client-side health |
| Partition | Subsets cannot talk | Split brain risk, stale reads | Quorums, fencing, CP/AP choices (module 05) |
| Byzantine / corruption | Wrong data, bit-flips, bad logic | Checksums fail, silent wrong answers | Checksums, end-to-end validation, scrubbing |
| Overload | Demand exceeds capacity | Latency hockey stick, errors | Admission control, shedding, autoscale, backpressure |
| Correlated / common-mode | Many components share a cause | Everything fails together | Diversity, cells, staged rollout |
| Operator / change | We did it ourselves | Starts at a deploy or config push | Canaries, flags, rollbacks, tool guard rails |
| Metastable | Self-sustaining overload after trigger ends | Outage persists after the cause is fixed | Break the feedback loop; see section 9 |

Two properties make **gray failure** (Huang et al., "Gray Failure: The Achilles' Heel of Cloud-Scale Systems", HotOS 2017) the hardest class: the failure is *differential observability* (the component's own health checks say fine while applications experience errors), and the binary healthy/unhealthy model of most failure detectors cannot represent it. Examples: a NIC dropping 2% of packets, a disk with 300 ms write stalls, a node that answers `/health` from a dedicated thread while its worker pool is wedged, an AZ with one flapping switch. You reproduce this in Lab 6 with `sdm proxy` `drop_rate`. The tooling response is application-level failure detection from the caller's perspective: outlier ejection on observed error rates and latencies, not only active probes.

The classic reference list is Deutsch's "Eight Fallacies of Distributed Computing" (the network is reliable, latency is zero, bandwidth is infinite, the network is secure, topology doesn't change, there is one administrator, transport cost is zero, the network is homogeneous). Every mechanism below exists because one of them is false.

## 5. Timeouts and deadlines

### 5.1 Why every call needs a timeout

A call with no timeout is a promise to wait forever for a machine you don't control. Defaults are worse than you expect: on Linux the default `tcp_syn_retries=6` gives a connect attempt to a black-holed address about 127 seconds before failure; TCP keepalive defaults to 7200 s of idle before the first probe; many HTTP client libraries default to *no* read timeout. A thread blocked for 127 s per request at 100 requests/s needs 12,700 threads.

Three timeouts, distinct purposes:

| Timeout | Bounds | Typical value (assumption: same-region datacenter) | Failure it detects |
|---|---|---|---|
| Connect | TCP (and TLS) handshake | 100-500 ms; 3x RTT plus margin; cross-region 1-2 s | dead host, black-holed route, SYN backlog full |
| Read / response (per-attempt) | time to first byte and between bytes | a multiple of the healthy p99.9 (e.g. 2-5x) | hung server, slow dependency |
| Total / deadline | end-to-end for the whole operation, all attempts | what the *user* will wait for (e.g. 1-3 s for interactive) | everything, including retries and queues |

Choosing a per-attempt timeout is a trade-off between two errors. Too short: you abort requests that would have succeeded, causing retries (more load) at the worst moment. Too long: you hold resources, and the retry that could have succeeded is not attempted before the deadline. A defensible method: measure the **healthy** latency distribution of the callee, set the per-attempt timeout near p99.9 (or p99 if you hedge or retry cheaply), and verify the false-timeout rate is under the error budget you are willing to spend (e.g., < 0.1%). Re-evaluate when the distribution changes. Remember timeouts are also **queue bounds**: by Little's law a timeout T on a service handling rate lambda caps in-flight work from that dependency at roughly `lambda * T` if all calls are slow.

### 5.2 Deadline propagation

Per-hop timeouts are insufficient in a call chain. If the user waits 2 s and service A gives B a fixed 5 s timeout, B (and B's call to C) continue working long after the user left: orphaned, useless work that consumes exactly the capacity you need during recovery. The fix is a **deadline**: an absolute time (or remaining budget) propagated with the request; each hop subtracts what has been spent and passes on the remainder, refuses to start work with insufficient remaining budget, and sets its downstream timeout to `min(local_cap, remaining - reserve)`. gRPC does this natively (`grpc-timeout` header carries a relative remaining time; Go and Java propagate the context deadline); with plain HTTP you define a header such as `X-Request-Deadline-Ms`.

Send a **relative** remaining budget over the wire, not an absolute timestamp: clocks across machines skew by milliseconds to seconds. Cost of relative: you lose network transit time between hops (typically sub-millisecond intra-AZ; account for it in the reserve).

Rules for timeouts inside a chain, with `t_X` the timeout A uses to call X, and retries r:

* `t_A->B` must exceed the legitimate worst-case time of B including B's own downstream calls and retries; else A abandons work B will complete (wasted) and A retries into B (amplifying).
* Total work attempted by A for one inbound request is bounded by the inbound deadline, not by `attempts * per_attempt_timeout`.
* A server should **check the deadline before starting expensive work**, and after each blocking stage, and abandon if expired.

### 5.3 Rust: a deadline type

Relative on the wire, absolute (monotonic `Instant`) in process, and returns `None` when there is no time to even start. Verified with `rustc --edition 2024`:

```rust
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
struct Deadline(Instant);

impl Deadline {
    fn after(d: Duration) -> Self { Deadline(Instant::now() + d) }
    fn remaining(&self) -> Option<Duration> {
        self.0.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
    }
    /// Per-call timeout: min(local cap, remaining - reserve for our own post-processing).
    /// None means "do not even start".
    fn timeout_for_call(&self, local_cap: Duration, reserve: Duration) -> Option<Duration> {
        let rem = self.remaining()?.checked_sub(reserve)?;
        if rem.is_zero() { None } else { Some(rem.min(local_cap)) }
    }
    fn to_header(&self) -> String { // relative budget on the wire, immune to clock skew
        format!("{}", self.remaining().map_or(0, |d| d.as_millis()))
    }
    fn from_header(v: &str) -> Option<Self> {
        v.parse::<u64>().ok().map(|ms| Deadline::after(Duration::from_millis(ms)))
    }
}

fn main() {
    let d = Deadline::after(Duration::from_millis(300));
    let t = d.timeout_for_call(Duration::from_millis(1000), Duration::from_millis(20)).unwrap();
    assert!(t <= Duration::from_millis(280));
    let wire = d.to_header();
    let d2 = Deadline::from_header(&wire).unwrap();
    assert!(d2.remaining().unwrap() <= Duration::from_millis(300));
    std::thread::sleep(Duration::from_millis(320));
    assert!(d.timeout_for_call(Duration::from_secs(1), Duration::ZERO).is_none());
    println!("ok");
}
```

## 6. Retries

### 6.1 When retrying is safe and worthwhile

Retries convert transient faults into successes: if a failure has probability p independently per attempt, k attempts fail together with probability p^k. 1% failures with up to 3 attempts become 0.0001% (if independent). They are also the single largest source of self-inflicted outages. Before retrying, answer four questions:

1. **Is the failure plausibly transient?** Retry connect errors, timeouts, 503/429 with `Retry-After`, resets. Do not retry 400/401/403/404/409/422, or deterministic bugs (a poison request retried 3x is 3x the damage).
2. **Is the operation idempotent?** Per RFC 9110, GET, HEAD, PUT, DELETE, OPTIONS are idempotent by definition; POST and PATCH are not. A timed-out POST that succeeded and is retried charges the customer twice. Make non-idempotent operations idempotent (section 11) before enabling retries.
3. **Is there a deadline left?** Retrying after the caller has given up is pure waste.
4. **Is the failure a symptom of overload?** If the dependency is failing because it is overloaded, a retry adds load to the thing that needs relief. Treat overload signals (503 from admission control, 429, breaker open) as *do not retry here*, or retry only against a different replica and only within budget.

### 6.2 Retry amplification

In a call chain of depth n where each tier makes up to `m = 1 + r` attempts against the next, the worst-case load multiplier on the deepest tier is `m^n`. With 3 retries (m = 4) and 3 tiers calling downward: 4^3 = 64x. Even at m = 2 (one retry), depth 5 gives 32x. This is not theoretical; it is the first thing you will reproduce in Lab 2. It happens exactly when the system is least able to take it: the deepest tier is failing, which causes *every* upper-tier call to fail and retry.

```mermaid
sequenceDiagram
  participant U as Client
  participant A as Service A (3 attempts)
  participant B as Service B (3 attempts)
  participant D as DB (failing)
  U->>A: 1 request
  A->>B: attempt 1
  B->>D: attempt 1
  B->>D: attempt 2
  B->>D: attempt 3 (fail)
  A->>B: attempt 2
  B->>D: 3 more attempts
  A->>B: attempt 3
  B->>D: 3 more attempts
  Note over D: 9 DB attempts for 1 user request; 27 with a third tier, plus client retries
```

Mitigations, in order of effectiveness:

* **Retry at one layer only** (usually the outermost or the one with the best context). Inner layers fail fast and report a retry-ineligible or "already retried" signal.
* **Retry budgets**: cap retries as a fraction of recent traffic. Google's SRE book recommends a per-request limit (up to about 3 attempts) and a per-client budget (retries not exceeding about 10% of requests). gRPC specifies **retry throttling** as a token bucket: each failure removes one token, each success adds `tokenRatio` (e.g. 0.1), and retries are suppressed when tokens fall below half of `maxTokens`. Envoy has a retry budget (percent of active requests) as well. With a 10% budget the worst-case multiplier across n tiers is `1.1^n` (1.33 at n = 3), a bound, not a hope.
* **Jittered exponential backoff** (6.3).
* **Deadlines** (5.2).
* **Server hints**: `Retry-After`, or a response flag meaning "I am overloaded, do not retry".
* **Do not retry on breaker-open or admission rejection.**

Expected attempts per request under failure probability p with k allowed attempts: `E = (1 - p^k) / (1 - p)`. At p = 0.5 and k = 3, E = 1.75x load. At p = 1, E = k. The load multiplier is highest exactly when failure is total, which is why a *budget* (a ratio of recent successes) is the right control, not a fixed attempt count.

### 6.3 Backoff and jitter

Exponential backoff alone synchronizes clients: everyone who failed at t0 retries at t0 + b, t0 + 3b, ... in lockstep waves. Jitter spreads them. From Marc Brooker's AWS Architecture Blog post "Exponential Backoff and Jitter" (2015), with `cap`, `base`, attempt number `n`:

* Full jitter: `sleep = uniform(0, min(cap, base * 2^n))`. Fewest total calls in his simulations; simple.
* Equal jitter: half fixed, half random. Keeps a minimum delay.
* Decorrelated jitter: `sleep = min(cap, uniform(base, prev_sleep * 3))`. Next sleep depends on the previous, not on the attempt number.

Pick full or decorrelated; skip no-jitter. Jitter also applies to periodic work (cron at :00, token refresh, cache TTLs, heartbeat intervals) for the same reason.

### 6.4 Rust: retry with decorrelated jitter

The loop is parameterized over a `sleep` closure and an operation that classifies its own outcome, so it is deterministic and testable. Verified to compile; the RNG is a toy xorshift (use a real one in production):

```rust
use std::time::Duration;

struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        self.0 = x; x
    }
    /// uniform in [lo, hi]
    fn range(&mut self, lo: u64, hi: u64) -> u64 { lo + self.next() % (hi - lo + 1) }
}

/// Decorrelated jitter: sleep = min(cap, uniform(base, prev * 3))
fn decorrelated(base: Duration, cap: Duration, prev: Duration, rng: &mut XorShift) -> Duration {
    let hi = (prev.as_millis() as u64 * 3).max(base.as_millis() as u64);
    let ms = rng.range(base.as_millis() as u64, hi);
    Duration::from_millis(ms).min(cap)
}

#[derive(Debug)]
enum Outcome<T, E> { Ok(T), Retryable(E), Fatal(E) }

fn retry<T, E>(
    max_attempts: u32,
    base: Duration,
    cap: Duration,
    rng: &mut XorShift,
    mut sleep: impl FnMut(Duration),
    mut op: impl FnMut(u32) -> Outcome<T, E>,
) -> Result<T, E> {
    let mut prev = base;
    for attempt in 1..=max_attempts {
        match op(attempt) {
            Outcome::Ok(v) => return Ok(v),
            Outcome::Fatal(e) => return Err(e),
            Outcome::Retryable(e) if attempt == max_attempts => return Err(e),
            Outcome::Retryable(_) => {
                prev = decorrelated(base, cap, prev, rng);
                sleep(prev);
            }
        }
    }
    unreachable!("max_attempts must be >= 1")
}

fn main() {
    let mut rng = XorShift(0x9E3779B97F4A7C15);
    let mut slept = Vec::new();
    let r: Result<&str, &str> = retry(5, Duration::from_millis(100), Duration::from_secs(10), &mut rng,
        |d| slept.push(d),
        |n| if n < 4 { Outcome::Retryable("503") } else { Outcome::Ok("done") });
    assert_eq!(r, Ok("done"));
    assert_eq!(slept.len(), 3);
    assert!(slept.iter().all(|d| *d >= Duration::from_millis(100) && *d <= Duration::from_secs(10)));
    println!("{:?}", slept);
}
```

Not shown but required in production: a deadline check before each attempt (use the type in 5.3), a retry budget shared across calls to the same dependency, and honoring `Retry-After` as a lower bound on the sleep.

### 6.5 Hedged requests

For read-mostly, idempotent, latency-critical fan-out, send a second copy of a request if the first has not completed by roughly the p95 latency, take the first reply, and cancel the other. Dean and Barroso, "The Tail at Scale" (CACM, 2013) explains why: with fan-out of 100 and per-call p99 of 1 s, the probability that a user request sees at least one slow call is 1 - 0.99^100, about 63%. Hedging at p95 adds about 5% load and, in the paper's BigTable benchmark, cut the 99.9th percentile of a fan-out read dramatically. The risk: under overload hedging is retrying; gate it behind the same budget and disable it when the backend reports saturation.

## 7. Circuit breakers

A circuit breaker (Nygard, *Release It!*; Fowler's write-up) stops calling a dependency that is failing, so that (a) the caller fails fast instead of holding resources, and (b) the dependency gets quiet in which to recover.

```mermaid
stateDiagram-v2
  [*] --> Closed
  Closed --> Open: failure ratio >= threshold over >= min_calls
  Open --> HalfOpen: open_for elapsed
  HalfOpen --> Closed: N probe successes
  HalfOpen --> Open: any probe failure
```

Parameters, and what each costs:

| Parameter | Typical | Too low | Too high |
|---|---|---|---|
| Failure threshold (ratio, not count) | 50% over the window | trips on noise, outages for blips | does not protect |
| Minimum calls in window | 10-50 | trips on 2 of 3 failures at low traffic | never trips at low traffic |
| Window | count-based 20-100 calls or time-based 10-60 s | jumpy | slow reaction |
| Open duration | 5-30 s (with jitter across instances) | probes too early; flaps | prolongs the outage after recovery |
| Half-open probes | 1-5 concurrent | single probe is noisy | probes themselves overload |
| What counts as failure | timeouts, 5xx, connect errors; not 4xx | | counting 4xx trips on bad clients |

Practicalities that bite:

* **Per-dependency and per-host granularity.** One breaker for "the payments service" opens when one of 10 replicas is bad and ejects the 9 good ones. Prefer per-endpoint (host) breakers or outlier ejection with a cap (Envoy's outlier detection defaults to ejecting at most 10% of hosts, `max_ejection_percent`), and a "panic" mode: when too few hosts are healthy, route to all of them (Envoy's panic threshold defaults to 50% healthy), because sending all traffic to the remaining 20% healthy hosts overloads them.
* **Slow is failure.** Count calls slower than a threshold as failures (slow-call rate threshold in resilience4j), or the breaker stays closed while threads pile up.
* **Open must return something.** Fail fast with a fast error, a cached value or a fallback (section 10). A breaker that returns an error triggers the caller's own retry logic; make the error non-retryable.
* **Half-open must admit few.** Otherwise recovery equals a thundering herd.
* **Instance-local vs shared state.** Local breakers need no coordination but each instance learns on its own (N instances each burn `min_calls` failures). Shared breakers add a dependency. Local is the standard.
* Breakers add a failure mode: **flapping** and stuck-open bugs. Export the state as a metric and alert on time-in-open.
* Hystrix (Netflix) popularized the pattern and is in maintenance mode since 2018; resilience4j is the JVM successor; service meshes (Envoy/Istio) provide it as connection-pool circuit breaking plus outlier detection.

### 7.1 Rust: the state machine

State carried in the enum, time passed in (so it is deterministic to test), failure ratio over a count-based ring window, bounded probes. Verified:

```rust
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Closed,
    Open { until: Instant },
    HalfOpen { in_flight: u32, successes: u32 },
}

struct Breaker {
    state: State,
    window: Vec<bool>, // ring buffer of recent outcomes: true = failure
    pos: usize,
    filled: usize,
    min_calls: usize,
    failure_ratio: f64,
    open_for: Duration,
    probes: u32, // max concurrent half-open probes, also successes required to close
}

#[derive(Debug, PartialEq)]
enum Admit { Yes, No }

impl Breaker {
    fn new(window: usize, min_calls: usize, failure_ratio: f64, open_for: Duration, probes: u32) -> Self {
        Breaker { state: State::Closed, window: vec![false; window], pos: 0, filled: 0,
                  min_calls, failure_ratio, open_for, probes }
    }
    fn reset_window(&mut self) { self.window.iter_mut().for_each(|x| *x = false); self.pos = 0; self.filled = 0; }

    fn admit(&mut self, now: Instant) -> Admit {
        match self.state {
            State::Closed => Admit::Yes,
            State::Open { until } if now >= until => {
                self.state = State::HalfOpen { in_flight: 1, successes: 0 };
                Admit::Yes
            }
            State::Open { .. } => Admit::No,
            State::HalfOpen { in_flight, successes } => {
                if in_flight < self.probes {
                    self.state = State::HalfOpen { in_flight: in_flight + 1, successes };
                    Admit::Yes
                } else { Admit::No }
            }
        }
    }

    fn record(&mut self, now: Instant, failed: bool) {
        match self.state {
            State::Closed => {
                self.window[self.pos] = failed;
                self.pos = (self.pos + 1) % self.window.len();
                self.filled = (self.filled + 1).min(self.window.len());
                if self.filled >= self.min_calls {
                    let f = self.window[..self.filled.min(self.window.len())].iter().filter(|x| **x).count();
                    if f as f64 / self.filled as f64 >= self.failure_ratio {
                        self.state = State::Open { until: now + self.open_for };
                        self.reset_window();
                    }
                }
            }
            State::HalfOpen { in_flight, successes } => {
                if failed {
                    self.state = State::Open { until: now + self.open_for };
                } else if successes + 1 >= self.probes {
                    self.state = State::Closed;
                    self.reset_window();
                } else {
                    self.state = State::HalfOpen { in_flight: in_flight.saturating_sub(1), successes: successes + 1 };
                }
            }
            State::Open { .. } => {} // late result from before the trip: ignore
        }
    }
}

fn main() {
    let t0 = Instant::now();
    let mut b = Breaker::new(20, 10, 0.5, Duration::from_secs(5), 2);
    for _ in 0..10 { assert_eq!(b.admit(t0), Admit::Yes); b.record(t0, true); }
    assert!(matches!(b.state, State::Open { .. }));
    assert_eq!(b.admit(t0 + Duration::from_secs(1)), Admit::No);
    let t1 = t0 + Duration::from_secs(6);
    assert_eq!(b.admit(t1), Admit::Yes);
    assert_eq!(b.admit(t1), Admit::Yes);
    assert_eq!(b.admit(t1), Admit::No); // probe budget exhausted
    b.record(t1, false);
    b.record(t1, false);
    assert_eq!(b.state, State::Closed);
    println!("ok {:?}", b.state);
}
```

Note the two deliberate decisions: late results that arrive after the breaker opened are ignored (they describe the past), and the window is reset on closing so that old failures do not immediately re-trip the breaker.

## 8. Bulkheads, load shedding, and admission control

### 8.1 Bulkheads

A ship's bulkheads partition the hull so that one breach floods one compartment. In software: give each dependency (or tenant, or request class) its own bounded pool of the scarce resource, so that exhaustion of one cannot starve the rest.

Sizing by Little's law: concurrency needed `N = lambda * W`. A service sending 2,000 req/s to a dependency with healthy latency 50 ms needs about 100 concurrent slots. If the dependency degrades to 2 s, the same arrival rate needs 4,000 slots: a shared 500-thread pool is exhausted in 0.25 s (500 / 2,000 per second), and now *all* endpoints, including those not touching the slow dependency, are dead. This is the mechanism behind most "one slow dependency took down the whole service" incidents. With a bulkhead of 150 slots for that dependency, calls beyond slot 150 are rejected immediately (fail fast), the remaining 350 threads serve everything else, and the damage is limited to the endpoints that need the dependency.

| Bulkhead type | Isolation | Cost | Use when |
|---|---|---|---|
| Semaphore (counting permits) | in-process, same threads | cheapest; no thread hop | async/non-blocking code; fast-failing |
| Thread pool per dependency | threads | context switch, memory per thread, queue tuning | blocking clients that cannot be made to time out reliably |
| Connection pool per dependency/tenant | sockets | idle connections held | database and HTTP clients |
| Process / container limits | CPU, memory | scheduling overhead | noisy neighbors, untrusted work |
| Separate deployment (per tenant tier, per request class) | everything | operational and cost overhead | critical vs batch traffic; large tenants |

Choose bulkhead size from the dependency's capacity share you are willing to give it, **not** from "whatever makes the tests pass". Queue in front of a bulkhead must be small or absent: a bulkhead with a deep queue is just a queue (section 9).

### 8.2 Rust: bulkhead semaphore

Fail-fast when the wait queue is full, bounded wait otherwise, RAII release. Verified:

```rust
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct Bulkhead { permits: Mutex<usize>, cv: Condvar, max_wait_queue: usize, waiting: Mutex<usize> }
struct Permit<'a>(&'a Bulkhead);

#[derive(Debug, PartialEq)]
enum Reject { Full, Timeout }

impl Bulkhead {
    fn new(permits: usize, max_wait_queue: usize) -> Self {
        Bulkhead { permits: Mutex::new(permits), cv: Condvar::new(), max_wait_queue, waiting: Mutex::new(0) }
    }
    fn acquire(&self, wait: Duration) -> Result<Permit<'_>, Reject> {
        let mut p = self.permits.lock().unwrap();
        if *p > 0 { *p -= 1; return Ok(Permit(self)); }
        {
            let mut w = self.waiting.lock().unwrap();
            if *w >= self.max_wait_queue { return Err(Reject::Full); } // shed instead of queueing
            *w += 1;
        }
        let (mut p, res) = self.cv.wait_timeout_while(p, wait, |p| *p == 0).unwrap();
        *self.waiting.lock().unwrap() -= 1;
        if res.timed_out() && *p == 0 { return Err(Reject::Timeout); }
        *p -= 1;
        Ok(Permit(self))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) { *self.0.permits.lock().unwrap() += 1; self.0.cv.notify_one(); }
}

fn main() {
    let b = Arc::new(Bulkhead::new(2, 1));
    let a = b.acquire(Duration::from_millis(10)).unwrap();
    let c = b.acquire(Duration::from_millis(10)).unwrap();
    assert_eq!(b.acquire(Duration::from_millis(20)).err(), Some(Reject::Timeout));
    drop(a);
    let d = b.acquire(Duration::from_millis(10)).unwrap();
    drop((c, d));
    println!("ok");
}
```

### 8.3 Load shedding and admission control

Overload means arrival rate exceeds the service rate. A system has exactly three options: do the work late (queue), do less work per request (degrade), or refuse some work (shed). Queueing without bound converts overload into unbounded latency; degradation has limits; so shedding is the backstop. The goal is to maximize **goodput** (useful completed work) at the cost of rejecting the excess, so that the accepted requests are served fast and the rejected ones fail fast and can fail over or retry later.

Mechanisms:

* **Concurrency limit (preferred signal).** Reject when in-flight requests exceed a limit. In-flight directly measures queue depth and is self-correcting: slow service means more in-flight means shedding sooner. Static limit from Little's law at your latency target (`limit = target_throughput * target_latency`), or **adaptive**: AIMD or gradient-based algorithms (Netflix's `concurrency-limits` library, inspired by TCP Vegas and AIMD) increase the limit while latency stays near its minimum and decrease it when latency inflates.
* **Rate limit (token bucket).** Good for fairness and abuse, poor as an overload control because capacity varies with request cost and dependency health.
* **Queue-delay based (CoDel).** Nichols and Jacobson, "Controlling Queue Delay" (ACM Queue, 2012): drop based on *sojourn time* staying above a target (5 ms in their network setting) for an interval, not queue length. In services: reject requests whose queue wait exceeds a target (e.g., 20-50 ms), regardless of length.
* **Priority / criticality.** Google's RPC system attaches a criticality (the SRE book names CRITICAL_PLUS, CRITICAL, SHEDDABLE_PLUS, SHEDDABLE); under overload lower classes are shed first and the criticality propagates down the call chain. Without it, shedding drops checkout and prefetch with equal probability.
* **Expired-request dropping and LIFO.** Under overload, a FIFO queue serves the *oldest* requests, whose clients have probably timed out: pure waste. Drop requests whose deadline passed; consider adaptive LIFO (serve newest first when the queue is long; Facebook described this in "Fail at Scale", ACM Queue 2015), which sacrifices fairness to serve requests whose clients still wait.
* **Reject cheaply.** The rejection path must cost far less than serving (check before parsing the body, before authenticating if you can, before touching the database). A shedder that burns 30% of the CPU per rejected request does not shed.
* **Shed early, shed at the edge.** Rejecting at the load balancer or first tier saves all downstream work.

Return **503 with `Retry-After`** (or 429 for per-client limits), and make the client treat it as non-retriable within the same deadline unless budgeted.

Trade-offs table:

| Strategy | Strengths | Weaknesses | Use | Avoid |
|---|---|---|---|---|
| Unbounded queue | no errors at small overloads | latency unbounded; memory; zombie work | nothing real-time | request/response with deadlines |
| Bounded queue, reject when full | simple | length is a poor proxy for delay when service time varies | batch/worker queues | variable-cost requests as only control |
| Concurrency limit | measures real load; adapts | needs tuning; head-of-line effects | RPC servers, default choice | very long streaming calls |
| Token-bucket rate limit | fairness; abuse; cost control | blind to capacity | tenant quotas, public APIs | as the only overload protection |
| CoDel / queue-delay | adapts to service time | more complex | queues with mixed workloads | trivial services |
| Priority shedding | protects critical paths | needs classification discipline | multi-class systems | when everything is "critical" |

## 9. Queues, overload, and metastable failures

### 9.1 The hockey stick

For an M/M/1 queue with utilization rho = lambda/mu, mean time in system is `W = 1 / (mu - lambda) = (1/mu) / (1 - rho)`. At rho = 0.5 that is 2x the service time, at 0.9 it is 10x, at 0.99 it is 100x. Percentiles are worse (p99 of the M/M/1 sojourn time is `ln(100)` = 4.6x the mean). With variable service times (high coefficient of variation) the Pollaczek-Khinchine formula adds a factor `(1 + C_s^2) / 2`. Run `sdm sim queue --arrival-rate 900 --service-rate 1000 --servers 1 --service-dist exp --duration 600s` and again with 950 and 990 to see it; module 02 covers this. The key reliability insight is what happens **beyond** rho = 1.

If lambda > mu for any sustained time, an unbounded queue grows at `lambda - mu` per second, latency grows at the same rate relative to mu, and this continues until something breaks. The more important and more surprising fact: **even when the load falls back below capacity, the queue drains at only `mu - lambda`, which can be tiny.** At mu = 1000/s and lambda = 900/s, the drain rate is 100 requests/s; a backlog of 5,000 takes 50 seconds to clear, during which every request waits >= 5 s.

### 9.2 Goodput collapse: a worked model

Take a FIFO server with capacity 1,000 req/s, clients that give up after 1 s, and a normal load of 900 req/s. A 10-second spike to 1,500 req/s builds a backlog of about 5,000 requests (5 s of work). After the spike ends, every request is served after waiting about 5 s, *longer than the client timeout*. The server is 100% busy, producing responses nobody reads. Goodput is ~0 for the 50 seconds it takes to drain, even though the load is below capacity. If clients retry on timeout, the effective arrival rate is above capacity and the backlog never drains.

The toy fluid model (100 ms ticks, 60 s horizon, 10 s spike; verified to compile; **approximate and crude**, it ignores that retried work is mostly duplicate) gives, for roughly 60,000 originally offered requests:

```rust
use std::collections::VecDeque;

/// Fluid FIFO server, 100 ms ticks. Each queued cohort: (birth_tick, count, attempt).
/// A client abandons after TIMEOUT ticks and (if attempts remain) sends a fresh request.
fn run(shed_expired: bool, max_attempts: u32) -> (u64, u64, usize) {
    const MU: f64 = 100.0;          // 1000 req/s capacity, per 100 ms tick
    const TIMEOUT: u64 = 10;        // 1 s client timeout
    let mut q: VecDeque<(u64, f64, u32)> = VecDeque::new();
    let (mut good, mut zombie) = (0.0, 0.0);
    let mut late_retries: VecDeque<(u64, f64, u32)> = VecDeque::new(); // cohorts awaiting their timeout
    let mut peak = 0usize;
    for t in 0..600u64 {            // 60 s
        let lambda = if (50..150).contains(&t) { 150.0 } else { 90.0 }; // 10 s spike to 1500 rps
        q.push_back((t, lambda, 1));
        late_retries.push_back((t + TIMEOUT, lambda, 1));
        // clients whose request is still unanswered at its timeout retry
        while let Some(&(due, n, a)) = late_retries.front() {
            if due > t { break; }
            late_retries.pop_front();
            // fraction still unanswered = what remains in queue from that cohort
            let remaining: f64 = q.iter().filter(|c| c.0 == due - TIMEOUT && c.2 == a).map(|c| c.1).sum();
            let _ = n;
            if remaining > 0.0 && a < max_attempts {
                q.push_back((t, remaining, a + 1));
                late_retries.push_back((t + TIMEOUT, remaining, a + 1));
            }
        }
        let mut cap = MU;
        while cap > 0.0 {
            let Some(front) = q.front_mut() else { break };
            let expired = t - front.0 >= TIMEOUT;
            if expired && shed_expired { q.pop_front(); continue; } // free: no work done
            let take = front.1.min(cap);
            front.1 -= take; cap -= take;
            if expired { zombie += take } else { good += take }
            if front.1 <= 1e-9 { q.pop_front(); }
        }
        peak = peak.max(q.len());
    }
    (good as u64, zombie as u64, peak)
}

fn main() {
    for (label, shed, attempts) in [("fifo, retries x3, no expiry check", false, 3),
                                    ("fifo, no retries", false, 1),
                                    ("fifo, retries x3, drop expired", true, 3)] {
        let (g, z, p) = run(shed, attempts);
        println!("{label:36} good={g:6} wasted={z:6} peak_cohorts={p}");
    }
}
```

Output on my run (your numbers will match, since it is deterministic):

```
fifo, retries x3, no expiry check    good=  7350 wasted= 52150
fifo, no retries                     good= 10900 wasted= 48600
fifo, retries x3, drop expired       good= 56100 wasted=     0
```

Read the three rows: the same server and the same traffic yield 12% useful work with retries and no expiry check, 18% without retries (the backlog alone is enough to hurt), and 93% when expired requests are discarded for free. The lesson is the third row: **a server that does not check deadlines before doing work turns overload into a persistent outage.**

### 9.3 Metastable failures

Bronson, Aghayev, Charapko, Zhu, "Metastable Failures in Distributed Systems" (HotOS 2021), and Huang et al., "Metastable Failures in the Wild" (OSDI 2022), name this: a system in a stable *bad* state sustained by a feedback loop, which persists after the original trigger is removed. Vocabulary:

* **Trigger**: the event that pushes the system out of its stable good state (load spike, cache flush, brief slow dependency, deploy, failover). Not the root cause of the *outage*.
* **Sustaining effect**: the amplification loop that keeps it there. Examples: retries (work inflation), look-aside cache with a low hit ratio sending all traffic to the DB (a database that cannot serve the miss load never refills the cache), a connection-storm/handshake loop, GC death spirals (high memory leads to more GC and less throughput), a recovering node that is overloaded by its own catch-up replay, a bounded timeout shorter than the backlog latency (the model above).
* **Capacity-vs-load view**: a system has two stable operating points when its effective load depends on its own state. Fixing the trigger does nothing; you must *reduce load below the sustaining threshold* or *remove the amplification*.

Recovery playbook (in order of how fast they work, and each is a lab step): 1) stop the amplifier: disable retries or reduce the retry budget via config; open breakers manually; 2) shed load at the edge to well below capacity (below 50% is typical) until the queues drain; 3) drop expired/stale work and purge queues (accept losing the stale requests); 4) restore dependent state (warm the cache before readmitting full traffic; slow-start); 5) scale up capacity *only if* the new nodes do not themselves cold-start into the same trap; 6) ramp traffic back in steps. Prevention: design so that the system's *worst-case* effective load, including retries, is below capacity, or so that overload response (shedding) is cheaper than service, and rehearse recovery.

An important corollary: **autoscaling is not an overload defence on the timescale of the problem.** Launching instances takes tens of seconds to minutes (image pull, warmup, health gates); the failure unfolds in seconds. Autoscaling also frequently fails in exactly the failure case: new instances start cold, hammer dependencies, and fail their health checks.

## 10. Backpressure and graceful degradation

### 10.1 Backpressure

Backpressure propagates "slow down" upstream so that overload surfaces at the system's edge (where you can reject cheaply) and not as unbounded buffering in the middle. Mechanisms:

* TCP flow control (receive window): a slow reader stops the sender's writes. It protects memory, but inherits head-of-line blocking.
* **Bounded queues** between stages: a full queue blocks (or rejects) the producer. Rust's `std::sync::mpsc::sync_channel(n)` is the minimal example; `channel()` is unbounded and is an unbounded-memory bug if the producer can outrun the consumer.
* Pull-based consumption (Kafka consumers poll at their own pace; lag is the explicit buffer, visible and measurable) versus push (producer decides).
* Credit-based protocols (HTTP/2 flow-control windows, gRPC streaming, Reactive Streams `request(n)`).
* Rejection with a hint (503 + Retry-After) at request/response boundaries, where blocking the producer is impossible because there are many independent clients.

Rule: **every queue must have a bound and a defined behaviour at the bound** (block, drop-newest, drop-oldest, reject). Queue-based load leveling (put a queue between a bursty producer and a steady consumer) is valuable *only* when the work is asynchronous and tolerant of delay; applying it to a synchronous request path merely hides the overload until the latency SLO is already violated. Dead-letter queues bound poison-message damage: after N attempts, park the message.

### 10.2 Graceful degradation and fallbacks

When a non-critical dependency fails, return a worse but useful answer:

| Fallback | Example | Cost / risk |
|---|---|---|
| Stale cache | product page from cache older than TTL (stale-if-error) | serves old data; staleness bound must be acceptable |
| Static/default | generic recommendations instead of personalized | lower quality; precompute and keep warm |
| Feature disable | hide the reviews widget | needs UI that tolerates absence |
| Reduced fidelity | return top 10 instead of ranked 100; skip expensive enrichments | |
| Queue and promise | accept the order, process later | needs idempotency, status API, user messaging |
| Read-only mode | serve reads when the primary is down | writes rejected; clear UX |
| Fail open / fail closed | skip a fraud check vs. reject payment | security and money decisions; choose deliberately per control |

Fallbacks have their own failure modes. A fallback path that is rarely exercised is the least tested code in the system; test it in production through chaos experiments and by routing a small percentage of traffic through it. A fallback that calls another dependency (a cache that calls the DB) re-creates the dependency problem. Fallbacks should be *cheaper* than the primary path, not more expensive. And decide fail-open versus fail-closed for each security- or money-related check in the design document, not in the incident.

## 11. Idempotency

An operation is idempotent if applying it N >= 1 times has the same effect as applying it once. Retries, at-least-once queues (Kafka, SQS) and client double-clicks all deliver duplicates; "exactly-once delivery" is not achievable across failures, but **effectively-once processing** is: at-least-once delivery plus idempotent handlers.

Design for non-naturally-idempotent operations (create payment, send email):

1. Client generates an **idempotency key** (UUID) per logical operation, reused across retries (Stripe's `Idempotency-Key` header is the well-known API; there is an IETF draft).
2. Server stores `(key, request fingerprint, status, response)` with a unique constraint on key, atomically with the effect, in the same transaction if the store is the same.
3. Duplicate with same key and same fingerprint: return the stored response (or "in progress" for a concurrent one). Same key, different fingerprint: reject (422 or 409), because it is a client bug.
4. Keys expire after a window that exceeds the longest retry horizon (typically 24 h or more).

```sql
CREATE TABLE idempotency (
  key         text PRIMARY KEY,
  fingerprint bytea NOT NULL,
  state       text NOT NULL CHECK (state IN ('in_progress','done')),
  response    jsonb,
  created_at  timestamptz NOT NULL DEFAULT now()
);
-- inside the same transaction as the business write:
INSERT INTO idempotency(key, fingerprint, state) VALUES ($1, $2, 'in_progress')
ON CONFLICT (key) DO NOTHING;           -- 0 rows inserted => duplicate: SELECT and branch
```

The sharp edges: the *external* side effect (calling a payment provider, sending mail) cannot be rolled back by your transaction. Pass the same key downstream so that the provider dedupes, or use an outbox table written in the same transaction and a relay that retries with a stable message id. A crash between "effect done" and "key marked done" yields a duplicate unless the downstream dedupes. Also: naturally idempotent designs beat clever dedupe: `SET balance = X` is idempotent, `balance = balance + 5` is not; prefer upserts keyed by a business id (`PUT /orders/{id}`), versioned/conditional writes (`If-Match`, compare-and-set), and append-only ledgers with unique transaction ids.

## 12. Redundancy, replication, and health checking

### 12.1 Redundancy patterns

| Pattern | Capacity cost | Failover | Notes |
|---|---|---|---|
| N+1 (stateless pool) | 1/N extra | none needed (LB removes node) | default for stateless tiers |
| Active-passive (hot standby) | 100% idle | seconds to minutes; promotion | standby untested is a hope; fencing needed to avoid split brain |
| Active-active (stateless) | none idle if sized right | continuous | needs headroom for the surviving share |
| Active-active (stateful) | data conflicts | continuous | requires conflict resolution (CRDTs, LWW, per-key home region); see module 05 |
| Quorum replication (Raft/Paxos, Dynamo-style) | 2f+1 nodes tolerate f failures | automatic within election timeout (seconds) | writes pay a round trip to a majority |

Replication topology and failure semantics come from module 05; here the reliability content is: (a) async replication makes failover lossy (RPO > 0): the data you lost is the replication lag at the instant of failure (use `sdm util checksum` in the labs to measure it); (b) synchronous replication to another AZ costs a round trip per commit (cross-AZ RTT is on the order of 0.5-2 ms, hardware- and provider-dependent, measure it) and makes commits depend on the standby being up unless you configure quorum/ANY-style semantics; (c) every automatic failover needs **fencing**: the old primary must be prevented from accepting writes (STONITH, lease expiry, epoch numbers), or you get split brain. GitHub's 21 Oct 2018 incident is the canonical story of a brief (about 43 s) partition triggering an automated database failover that left data inconsistent across regions and took roughly a day to reconcile.

### 12.2 Health checking

| Check | Question | Consequence of failing | Should depend on |
|---|---|---|---|
| Liveness | is the process stuck beyond recovery? | restart it | the process only; never on dependencies |
| Readiness | can it take traffic now? | remove from the load balancer | its own warmup and local resources; **maybe** critical dependencies |
| Startup | has initialization completed? | delay other probes | init logic |
| Deep / dependency check | does the whole path work? | alert, not eject | run out-of-band, for alerting |

Hard-won rules:

* **Liveness must not check dependencies.** If the database blips and every pod's liveness probe fails, the orchestrator restarts the entire fleet, converting a database blip into a full outage plus cold start.
* **Readiness checking a shared dependency is correlated ejection.** If all instances share the dependency and the check fails everywhere, the load balancer has zero healthy backends. Load balancers should fail open: Envoy's panic threshold (default 50%) routes to all hosts when too many are unhealthy; HAProxy and cloud LBs have analogous modes. Facebook 2021 is the large-scale version of the failure.
* **Detect from the caller's perspective** (passive health checking, outlier detection) as well as active probes: it catches gray failure.
* **Use thresholds and hysteresis**: unhealthy after 3 consecutive failures, healthy after 2 successes, probe interval 2-10 s with jitter. Fast checks flap; slow checks extend the outage by interval times threshold (3 * 5 s = 15 s of sending traffic to a dead node, which is why you need retries too).
* Failure detectors in clusters (SWIM, phi-accrual: Hayashibara et al. 2004) output a suspicion level rather than a binary, which lets the application choose its threshold.

## 13. Cascading failures and recovery storms

### 13.1 How cascades propagate

Cascade patterns (Google SRE book, "Addressing Cascading Failures", is the canonical treatment):

1. **Load redistribution.** Node 1 of 4 fails; the survivors carry 33% more load; if they were above 75% utilization they now fail, redistributing again. The pool dies one by one. Prevention: N+k headroom at *peak*, not average.
2. **Resource exhaustion by slow dependency** (8.1): threads, connections, file descriptors, memory used by waiting requests.
3. **Retry amplification** (6.2).
4. **Health-check ejection spirals**: an overloaded node fails its check, is removed, and its load shifts to the rest.
5. **Memory pressure death spirals**: queues grow, GC time grows, throughput falls, queues grow.
6. **Cold-start load**: a restarted node with an empty cache or JIT-cold code at full traffic is overloaded instantly and dies again (crash loop). Slow-start/ramp (Envoy slow start, HAProxy `slowstart`) and admission limits during warm-up address it.
7. **Dependency cycles** (A calls B calls A) turn local overload into a distributed deadlock-like stall; avoid cycles in the call graph and, where unavoidable, cap depth.

### 13.2 Thundering herds on recovery

When the dependency returns, all waiting clients act at once.

| Herd | Trigger | Mitigation |
|---|---|---|
| Cache stampede | a hot key expires or the cache restarts; 10,000 requests miss simultaneously and hit the DB | request coalescing (single-flight: one loader per key, others wait); TTL jitter (+/- 10-20%); probabilistic early refresh; stale-while-revalidate; pre-warming |
| Reconnect storm | a DB or broker restarts; every client reconnects within one second; connection limits (e.g., Postgres `max_connections` default 100) and TLS handshakes saturate | jittered reconnect backoff; connection pooler (PgBouncer); accept-rate limits |
| Retry synchronization | everyone's backoff expires together | jitter (6.3) |
| Queue replay | a consumer returns after hours of lag and drains at full speed into a dependency | rate-limit replay; consumer concurrency caps; separate catch-up from live |
| Cron alignment | everyone runs at :00 | jittered schedules |
| Failover herd | a standby is promoted with a cold buffer pool | warm standbys; replay reads; gradual traffic shift (weighted DNS/LB) |

Recovery must be a ramp, not a switch. A good runbook step ends with "restore traffic in steps of 10%, 25%, 50%, 100%, holding each while p99 and error rate are in range".

## 14. Isolation by construction: fault domains, cells, shuffle sharding

### 14.1 Fault domains

A fault domain is a set of components that can fail together: a process, host, rack, AZ, region, a deployment, a config file, a dependency, a certificate, a DNS zone, a cloud account. List your domains explicitly in the design doc and for each critical function ask: how many independent copies exist across domains, and what are the shared dependencies (the dependency graph, not the box diagram). A tier-0 dependency (DNS, identity, config distribution, the deployment system itself) that cannot tolerate its own failure bounds everything above it. The AWS Builders' Library and the Google SRE book both stress **static stability**: data planes should continue operating with their last-known-good configuration when the control plane is unavailable, and should not need the control plane to recover.

### 14.2 Cell-based architecture

Partition the *entire* stack (compute, data, queues) into independent **cells**, each serving a subset of customers, with a thin routing layer in front. Each cell is a full copy with no cross-cell calls on the data path. A failure, poison request, bad deploy, or capacity exhaustion in one cell affects `1/C` of customers (C cells). Deploy to one cell at a time (a built-in canary: "cell zero" is internal or low-risk users). Capacity is added by adding cells with a *known tested maximum size*, which turns capacity planning into a repeatable unit and removes the surprises of scale beyond what has been tested. AWS describes this in "Reducing the scope of impact with cell-based architecture" (Builders' Library / whitepaper, 2019). Costs: a routing/mapping layer (itself a single point of failure, so keep it simple, static and heavily replicated), harder cross-customer features (analytics, global search), cell migration tooling, imperfect utilization (slack per cell), and more operational surface.

### 14.3 Shuffle sharding

Instead of every customer sharing every worker (blast radius 100%), or each customer on one dedicated shard (cheap isolation, but a shard with a poison customer takes its 1/C with it), assign each customer a random subset of k out of N workers. A customer whose traffic kills its k workers affects only those customers who share *all* k with it.

With N = 8 workers and k = 2, the number of distinct shards is C(8,2) = 28. Another customer shares both workers with the bad one with probability 1/28 = 3.6%; shares at least one with probability 1 - C(6,2)/C(8,2) = 1 - 15/28 = 46%, but sharing one worker still leaves the other healthy, and a client that retries across its two workers recovers. Compare with plain sharding into 4 shards of 2 workers, where 25% of customers are fully exposed. For Route 53, AWS described 2,048 virtual name servers with each domain assigned 4: C(2048, 4) is about 7.3e11 combinations, so two customers overlapping completely is vanishingly rare. In general, the fraction of customers fully affected by one bad customer is `1/C(N,k)`; it requires that clients know how to **fail over across their k workers** (retry on a different one, and use breakers per worker), and that the assignment is deterministic (hash of customer id) so that routing needs no shared state. Shuffle sharding does not help when the bad input is *every* customer's input (a platform-wide bug) or when the load is above the total capacity; it targets noisy neighbors and poison customers.

| Isolation | Blast radius of one bad tenant | Cost | Complexity |
|---|---|---|---|
| Shared pool | 100% | lowest | lowest |
| Rate limits per tenant | bounded by limit (not for poison requests) | low | low |
| Static shards | 1/S of tenants | medium | medium |
| Shuffle sharding | about 1/C(N,k) fully; partial for overlap | medium (virtual shards over shared nodes) | high (client failover) |
| Cells | 1/C of everything, including deploys | high (full stack copies) | highest |

## 15. Multi-AZ, multi-region, and disaster recovery

### 15.1 Scope of failure and corresponding design

| Failure scope | Examples | Design response | Typical cost |
|---|---|---|---|
| Process / host | OOM, kernel panic | redundancy in an AZ, supervisor restarts | low |
| AZ (building, power, network) | power loss, cooling, a bad network device | multi-AZ with N-1 capacity | moderate; cross-AZ transfer fees; ~1-2 ms commit latency if sync |
| Region | provider-wide control-plane failure, natural disaster | multi-region (active-passive or active-active) | high; 2x infra, data replication, ops |
| Provider / account | account compromise, billing lock, vendor outage | multi-account backups, immutable offsite copies, rarely multi-cloud | high |
| Logical (corruption, bad deploy, deletion) | `DELETE` without `WHERE`, ransomware, bug writing bad data | point-in-time recovery, versioned backups, soft deletes | moderate; **replication faithfully replicates the damage** |

Replication protects against hardware faults; **only backups protect against logical corruption.** Keep both.

### 15.2 RPO, RTO, and the DR tiers

* **RPO** (recovery point objective): the maximum tolerable data loss, measured in time. Determined by backup/replication frequency or lag.
* **RTO** (recovery time objective): the maximum tolerable time to restore service. Determined by detection + decision + provisioning + data restore + validation + traffic cutover.

The four strategies in AWS's "Disaster Recovery of Workloads on AWS" whitepaper (a clean taxonomy even outside AWS):

| Tier | Mechanism | RPO | RTO | Relative cost | Failure modes |
|---|---|---|---|---|---|
| Backup and restore | periodic backups to another region | hours | hours to a day (restore time scales with data size) | 1x | restore never tested; restore throughput lower than assumed |
| Pilot light | data replicated live; compute scaled to zero | seconds to minutes | tens of minutes to hours | 1.1-1.3x | scaling up needs capacity that may not be there in a regional event; stale AMIs/config |
| Warm standby | scaled-down full stack, live | seconds | minutes | 1.3-2x | standby drift; scale-up failure |
| Active-active | full stack serves traffic in both regions | near 0 (conflicts aside) | near 0 (seconds) | 2x+ | data conflicts, cross-region latency (about 60-100 ms US-EU, hardware- and route-dependent), shared global dependencies, a bad deploy hits both |

Cost multipliers are approximate. Two uncomfortable points: (1) active-active protects against regional failure but *not* against software faults, which you deploy to both regions; (2) an untested failover is a hypothesis. Public postmortems from several providers describe regional failovers that failed because the standby region lacked capacity, quota, or a dependency that turned out to live in the failed region.

Cross-region active-active data options (module 05): single-writer home region per entity (simple, writes pay cross-region latency for non-local users); multi-leader with conflict resolution (LWW loses data silently; CRDTs constrain data model); globally consistent databases (Spanner-style, commit wait and cross-region quorum latency on every write). State the choice in the trade-offs section of your design doc.

### 15.3 Backups and restore drills

* 3-2-1: three copies, two media/types, one off-site (and ideally one immutable, to survive ransomware or a compromised credential; object lock/WORM).
* A **physical** base backup plus **WAL archiving** gives point-in-time recovery (PITR) in Postgres: restore base, replay WAL to a target timestamp or LSN just before the bad `DELETE`. A logical `pg_dump` is portable but slow to restore (indexes rebuilt) and has a point-in-time of dump start.
* **RTO is dominated by restore throughput, not by backup size alone**: restoring 2 TB at a sustained 200 MB/s takes about 2.8 hours before WAL replay and index warm-up; at 50 MB/s, 11 hours. Measure on your own hardware (Lab 7 has you restore and time it) and assume the production figure is lower than the lab figure.
* **Restore drills** are the control: scheduled, automated, restoring into an isolated environment, verifying with row counts and checksums (`sdm util checksum`), and measuring elapsed time against RTO. Alert if the last successful restore is older than N days. GitLab 2017 is the textbook for not doing this.
* Backup failures are silent: empty files, truncated archives, expired credentials, encryption keys stored only in the system you are restoring. Monitor *backup success, size anomalies, and age of the newest restorable point*.

## 16. Chaos engineering and operating the system

### 16.1 Chaos engineering

The discipline, as defined in "Principles of Chaos Engineering" (principlesofchaos.org) and Rosenthal and Jones, *Chaos Engineering* (O'Reilly, 2020), as an experiment rather than breaking things for fun:

1. **Define steady state** as a measurable output (requests/s successfully served, p99, orders/min), not internals (CPU).
2. **Hypothesize** that it continues in the control and experiment groups: "if one of 3 cache nodes dies, p99 stays under 300 ms and error rate under 0.1%".
3. **Introduce real-world events**: instance loss, latency, partition, dependency error, clock skew, disk full, certificate expiry.
4. **Try to disprove** the hypothesis; compare against control.
5. **Minimize blast radius**: smallest scope that produces signal (one instance, 1% of traffic, one cell), with an automatic abort condition (a guard metric) and a kill switch that is tested.
6. **Automate and run continuously** once stable (Netflix's Chaos Monkey from about 2010-2011 terminated instances in production; later tools such as Gremlin and Chaos Mesh, and `sdm proxy` here).

Experiment template (use it in Lab 5 and the project):

| Field | Example |
|---|---|
| Hypothesis | with the product-service breaker open, `/home` returns 200 with fallback content for 99.9% of requests and p99 < 400 ms |
| Steady-state metric(s) | success ratio at `sdm load` client; p99; breaker state gauge |
| Injection | `sdm proxy` `latency_ms=3000` on service B for 120 s |
| Blast radius / abort | local compose only; abort if client error ratio > 5% for 20 s |
| Prediction | breaker opens within 10 s; error ratio < 1% after 15 s; recovers within 30 s of fault removal |
| Observation | measured values |
| Verdict and action | hypothesis held / refuted; ticket, owner, due date |

A refuted hypothesis is the *product*. Keep a hypothesis log; track predictions versus outcomes over time, which calibrates the team's mental model of the system.

**Game days**: scheduled exercises where the team (and ideally the on-call rotation) responds to injected failures with real tooling and no script. They test runbooks, dashboards, paging, access, communication, and the "how do we even get in" dependencies. Include a "failure of the tooling" scenario (the dashboard is down, the wiki is down).

### 16.2 Runbooks

A runbook is a **decision aid for a tired person at 3 a.m.** Contents: symptom (alert name), impact, first checks (three commands with expected output), mitigations ranked by speed and safety (rollback, flag off, shed, failover) with exact commands, escalation, and "do not" warnings. It should be linked from the alert, short, and tested during game days. Prefer automating the runbook step over documenting it, but keep a manual path. The best mitigations are *generic* (rollback, drain, failover, shed) and do not require knowing the cause. Mitigate first; root cause after.

### 16.3 Postmortems

Blameless does not mean consequence-free for systems; it means the analysis assumes the people acted reasonably with the information they had, and asks why the system made the failure possible or the action seem right. Structure (Google SRE book, "Postmortem Culture"): summary, impact (users, duration, SLO budget consumed), timeline (UTC, including detection and mitigation times), what went well / badly / where we got lucky, contributing factors, action items (owner, priority, due date, a measurable outcome), lessons.

On analysis technique: **"5 Whys" is a weak tool for complex systems**: it presumes a linear chain, stops where the investigator's knowledge or patience stops, tends to terminate at a person ("engineer ran the wrong command"), and produces one root cause where there are several. Allspaw's "Each necessary, but only jointly sufficient" and Cook's "How Complex Systems Fail" (1998) make the argument: in complex systems there is no single root cause; failures need several latent conditions to line up, each necessary and none sufficient alone. Use a **contributing-factors** analysis: for each factor ask what made it possible, what made it hard to detect, what made recovery slow, and what a different design would have made impossible. Prefer action items that remove a class of failure (a guard rail in the tool, a default of staged rollout) over those that ask people to be more careful. See also Dekker, *The Field Guide to Understanding 'Human Error'*, and Leveson, *Engineering a Safer World*. Track time-to-detect, time-to-mitigate and time-to-resolve; three separate numbers that improve by different investments.

## 17. Deployment safety

Many outages (some surveys put it near or above half; treat as approximate) trace back to a change. Make change a controlled experiment.

* **Progressive delivery**: deploy to one cell/AZ/1% (canary), compare canary against baseline on SLIs automatically (error rate, latency, saturation), hold for a bake time long enough to see diurnal and lazy effects (minutes for crashes, hours for leaks), then expand in waves (1%, 5%, 25%, 100%). Automatic rollback on SLI regression. Stagger across regions so a bad release hits one region first.
* **Feature flags** decouple deployment from release and give an instant kill switch; their costs are combinatorial test states and flag debt. Knight Capital is the cautionary tale about reuse of a flag's meaning. Flags need owners, expiry dates, and a safe default if the flag service is unreachable (local last-known value).
* **Configuration is code**: staged rollout, validation, diff review, and rollback for config. Cloudflare 2019 and many others are config incidents.
* **Rollbacks must be rehearsed and always possible.** The enemy of rollback is irreversible change: schema changes, data format changes, protocol changes. Design each release to be rollback-safe for one version back.
* **Schema migrations: expand, migrate, contract.** Both versions N and N+1 of the application run at the same time during a rolling deploy, so the schema must be compatible with both:
  1. *Expand*: add the new column/table (nullable or with default), deploy code that writes both and reads old; no destructive change.
  2. *Backfill* in throttled batches (watch replication lag and locks).
  3. *Switch reads* to the new schema (behind a flag).
  4. *Contract*: after the rollback window has passed, stop dual-writes and drop the old column.
  
  Postgres specifics: `ALTER TABLE ... ADD COLUMN` with a constant default is metadata-only since PG 11; adding a `NOT NULL` or foreign key validates under a lock: use `NOT VALID` then `VALIDATE CONSTRAINT`; `CREATE INDEX CONCURRENTLY`; set a `lock_timeout` on migrations so a blocked DDL does not queue behind a long transaction and block all subsequent queries behind it. Renaming a column is never a single step.
* **Protocol evolution**: add fields, never reuse tags or change meaning, tolerate unknown fields (module 03/serialization), deploy readers before writers.
* **Guard rails for operators**: tools that cap how much they act on at once (the S3 2017 lesson), dry-run by default, confirmation for destructive wide-scope commands, and *two-person* review for high-blast-radius changes.

## 18. Putting it together: the layered defence for one call

Defaults you can start from, to be tuned with measurement (all numbers approximate starting points, not rules):

1. Inbound request carries (or gets) a deadline; reject immediately if the remaining budget is under the minimum useful.
2. Admission control at the server: concurrency limit near `lambda_max * W_target`; reject beyond it with 503 + `Retry-After`; drop requests whose queue wait exceeds about 20-50 ms or whose deadline expired.
3. Outbound calls: per-dependency bulkhead sized by Little's law with headroom of 1.5x; connect timeout 200-500 ms; per-attempt timeout near healthy p99.9; `min(local, remaining - reserve)`.
4. Retry: only idempotent operations, only transient errors, at most 1-2 retries, jittered backoff, budget about 10% of requests, never on overload signals; at **one** layer.
5. Breaker around the dependency (per host or with outlier ejection), slow call counted as failure, jittered open time 5-30 s, few half-open probes.
6. Fallback for non-critical dependencies; a fail-open or fail-closed decision documented for critical ones.
7. Instances: liveness (self only), readiness (local plus warm-up), slow-start, LB panic/fail-open.
8. Metrics: saturation, in-flight, queue delay, rejected, retried (rate and ratio), breaker state, deadline-exceeded, per dependency, so that you can *see* each defence engage.

```mermaid
flowchart TD
  R[Request] --> DL{deadline left?}
  DL -- no --> X1[drop]
  DL -- yes --> AC{admit? concurrency and queue delay}
  AC -- no --> X2[503 + Retry-After]
  AC -- yes --> BR{breaker closed or probing?}
  BR -- no --> FB[fallback or fast error]
  BR -- yes --> BH{bulkhead permit?}
  BH -- no --> FB
  BH -- yes --> CALL[call with min of local and remaining timeout]
  CALL -- transient error and budget and idempotent --> CALL
  CALL -- ok --> OK[respond]
  CALL -- fail --> FB
```

## 19. Failure modes of the defences themselves

| Defence | How it fails | Symptom | Guard |
|---|---|---|---|
| Timeout too short | false timeouts, retry storms | error rate rises with *load*, success on repeat | set from healthy p99.9; alert on timeout ratio |
| Timeout too long | resource exhaustion | thread/connection pool saturation, latency = timeout | deadlines; bulkheads |
| Retries | amplification | downstream request rate >> upstream; rises during failure | budgets, one layer |
| Breaker | flapping; stuck open; trips on 4xx; opens for one bad host | oscillating error rate; fallback traffic high when dependency is fine | per-host, metrics, jittered open time |
| Bulkhead | too small: self-inflicted rejects; too big: no isolation | rejects at normal load; or none during incident | size by Little's law; review per release |
| Load shedder | sheds too late/too early; expensive rejection path; sheds critical traffic | CPU high with low goodput; goodput below capacity | priority, cheap reject, test at 2x load |
| Health checks | correlated ejection; flapping; probe load | all nodes unhealthy simultaneously | fail-open, local-only liveness, hysteresis |
| Autoscaling | too slow, cold nodes, oscillation, scaling on a dependency's failure | capacity arrives after the incident | headroom, predictive/scheduled scaling, scale on saturation |
| Failover | untested standby; split brain; capacity absent | failover fails or data diverges | drills, fencing, capacity reservations |
| Fallbacks | rarely exercised and broken; more expensive than primary | the fallback itself fails | exercise regularly via chaos |

## 20. Day-by-day plan (8 days, 1.5-3 h/day)

Reading references are to sections of this lesson. Lab and project numbers refer to `labs.md` and `project.md`; do the drills in `drills.md` on the day indicated, and finish with `review.md`.

| Day | Focus | Read | Do |
|---|---|---|---|
| 1 | Availability math, failure taxonomy, SLOs | 1-4 | `drills.md` section A (nines, composite SLA, burn rate). Lab 1: build the client-A-B-DB chain, baseline latency and error rate with `sdm load http`. |
| 2 | Timeouts, deadlines, retries | 5, 6 | Compile and extend the deadline and retry snippets. Lab 2: reproduce retry amplification with `sdm backend` `error_rate` and measure the multiplier against `(1+r)^n`; then add a budget. |
| 3 | Overload, queues, metastable failure | 9 | `sdm sim queue` hockey stick. Lab 3: metastable overload and recovery: spike, retries, backlog, then the recovery playbook; measure time-to-recover with and without expiry dropping. `drills.md` section B. |
| 4 | Cascades: slow dependency, bulkheads, breakers, shedding | 7, 8, 13 | Lab 4: cascading failure from one slow dependency using `sdm proxy` `latency_ms`; then fix with timeout, bulkhead, breaker, shedder, one at a time, recording the improvement of each. |
| 5 | Gray failure, health checks, redundancy | 4, 12 | Lab 6: partial failure with `sdm proxy` `drop_rate`; compare active probes to outlier ejection. `drills.md` section C. Start the project (read the catalogue of 12 scenarios and the behaviour contract; stand up the baseline). |
| 6 | Backups, DR, RPO/RTO | 15 | Lab 7: take a base backup and WAL archive, destroy the database, restore, measure RTO and RPO. `drills.md` section D (DR tier selection). Project: scenarios 1-4. |
| 7 | Chaos, game day, runbooks, postmortems, deployment safety | 16, 17, 14 | Lab 5: chaos experiments with a hypothesis log (at least five, at least one refuted). Lab 8 (if present): migration compatibility drill. Project: scenarios 5-8. |
| 8 | Integration, review | 18, 19 | Project: scenarios 9-12, postmortem write-ups and the design doc. `review.md` self-check and one interview prompt, timed. |

The project takes more than one day; budget it as extra sessions after day 8 or compress the labs. Lab numbering above follows the order planned in `labs.md`; if the files differ, `labs.md` is authoritative.

## 21. Anti-patterns and interview traps

* **"We have retries, so we are resilient."** Retries without budgets, idempotency and jitter are an outage multiplier. Say the number: `(1+r)^n`.
* **Parallel-availability arithmetic with correlated components.** Quoting 99.9999% for three replicas behind a shared config, deploy pipeline and database.
* **Health check that calls the database**, used for liveness. One database blip, whole fleet restarted.
* **Unbounded queues and thread pools.** Latency is then unbounded and the failure appears as memory exhaustion hours later.
* **One shared thread/connection pool** for all dependencies.
* **Same timeout everywhere** ("30 s, to be safe"), or a downstream timeout larger than the upstream deadline.
* **Circuit breaker returning errors that get retried.**
* **Autoscaling as the overload answer.** Too slow, cold, and aimed at the symptom.
* **Multi-region as a checkbox**, never failed over; standby without capacity or quota; global dependency in one region.
* **Backups never restored; backups in the same blast radius as the data** (same account, same credentials).
* **Postmortem that ends at "human error"**, or action items that are "be more careful", "add a code review", with no owner or date.
* **Chaos engineering in production before basic observability and abort conditions exist.**
* **Fail-open everywhere** (security hole) or **fail-closed everywhere** (self-inflicted outage); decide per control.
* **Treating the 99.99% SLO as a property of the code** rather than of the code, the deploy process, the dependencies and the humans.

Interview traps: (1) Candidate adds a cache or replicas without saying what happens at cold start or when the cache is down. (2) Candidate proposes retries at every layer. (3) "Exactly-once" asserted without idempotency or dedupe. (4) Failover described without detection time, fencing, and RPO. (5) No answer to "what breaks first at 2x load?"; a staff-level answer names the first saturated resource, the queue it creates, the bound on that queue, and what is shed. (6) Treating the database as infallible. (7) Not asking for the SLO and the cost of downtime before choosing the DR tier.

## 22. Further reading

Books:
* Michael T. Nygard, *Release It!* (2nd edition, Pragmatic Bookshelf, 2018): stability patterns (timeouts, circuit breakers, bulkheads) and anti-patterns.
* Betsy Beyer, Chris Jones, Jennifer Petoff, Niall Murphy (eds.), *Site Reliability Engineering* (O'Reilly, 2016): chapters on handling overload, addressing cascading failures, managing risk, SLOs, postmortem culture.
* Beyer, Murphy, Rensin, Kawahara, Thorne (eds.), *The Site Reliability Workbook* (O'Reilly, 2018): implementing SLOs, alerting on SLOs, canarying releases.
* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapter 8 (the trouble with distributed systems), replication, consistency.
* Casey Rosenthal and Nora Jones, *Chaos Engineering* (O'Reilly, 2020).
* Sidney Dekker, *The Field Guide to Understanding 'Human Error'* (3rd ed., CRC Press, 2014).
* Nancy Leveson, *Engineering a Safer World* (MIT Press, 2011).
* Alex Petrov, *Database Internals* (O'Reilly, 2019): replication, failure detection, consensus.

Papers and articles:
* Dean and Barroso, "The Tail at Scale", Communications of the ACM, 2013.
* Bronson, Aghayev, Charapko, Zhu, "Metastable Failures in Distributed Systems", HotOS 2021; Huang et al., "Metastable Failures in the Wild", OSDI 2022.
* Huang, Bansal, Dang, Lyu, et al., "Gray Failure: The Achilles' Heel of Cloud-Scale Systems", HotOS 2017.
* Richard I. Cook, "How Complex Systems Fail" (1998, short essay).
* Nichols and Jacobson, "Controlling Queue Delay", ACM Queue, 2012.
* Hayashibara, Defago, Yared, Katayama, "The Phi Accrual Failure Detector", 2004.
* Ben Maurer, "Fail at Scale", ACM Queue, 2015 (Facebook).
* Marc Brooker, "Exponential Backoff and Jitter" (AWS Architecture Blog, 2015); AWS Builders' Library: "Timeouts, retries, and backoff with jitter", "Workload isolation using shuffle-sharding", "Reducing the scope of impact with cell-based architecture", "Using load shedding to avoid overload", "Static stability using Availability Zones".
* AWS whitepaper, "Disaster Recovery of Workloads on AWS: Recovery in the Cloud".
* Principles of Chaos Engineering (principlesofchaos.org).
* Public postmortems: AWS S3 (2017), Cloudflare (2 Jul 2019), Facebook (4 Oct 2021), GitHub (21 Oct 2018), GitLab (31 Jan 2017).
* L. Peter Deutsch et al., "Fallacies of Distributed Computing" (Sun Microsystems, 1990s).

## 23. Module checklist

You are done when you can, without notes: derive the worst-case retry multiplier for a given chain and the bound under a 10% budget; size a bulkhead and a concurrency limit from Little's law; explain why a FIFO queue that does not check deadlines sustains an outage after the spike has ended; sketch the breaker state machine and defend each parameter; choose a DR tier from an RPO/RTO and a budget, and state what you would test; write a chaos hypothesis with an abort condition; and critique a postmortem that stops at one root cause.
