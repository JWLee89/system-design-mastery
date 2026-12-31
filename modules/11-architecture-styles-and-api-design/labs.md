# Module 11 labs: Architecture styles and API design

Twelve labs. Labs 1-5 price a boundary: what a network hop costs in latency, availability, tail latency and failure amplification, and which defences make the cost bearable. Labs 6-7 cover where to cut and how to move a cut without stopping the world (module-private schemas enforced by database roles, and a strangler facade). Labs 8-10 are API design under load and failure (pagination at scale, idempotent POST, compatibility and version skew). Labs 11-12 cover the overload contract of an API and the cost model of an architecture. Numbering follows the lesson's day plan (section 15 of `README.md`) loosely; this file is authoritative if they ever differ. The labs are independent unless a prerequisite says otherwise, except that lab 1 defines the `front` service (section 0.1) that labs 1-5 and 11 reuse.

Every lab has a **falsifiable expectation** (write your prediction in your lab notebook before you run anything) and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, Docker VM size and background load: check the *shape* and the *ratios*, and record the exact values you got. Keep one markdown file per lab: date, git SHA of this repo, commands, seeds, raw numbers, prediction versus outcome.

Language policy: when you must write a program you specify and test it through HTTP, SQL, files and CLI output. Use any language. Nothing here requires a particular language or framework.

---

## 0. Common setup (do once)

```sh
# From the repo root. Build the toolbox and put it on PATH.
cd tools && cargo build --release && cd ..
export PATH="$PWD/tools/target/release:$PATH"
sdm --help
which jq curl awk docker            # jq reads JSON reports; any JSON tool works

# cfg PORT 'JSON' sets runtime config on an sdm backend; stats PORT reads backend stats.
cfg()   { curl -fsS -X POST "http://localhost:$1/__admin/config" -H 'Content-Type: application/json' -d "$2"; echo; }
stats() { curl -fsS "http://localhost:$1/__admin/stats"; echo; }
# fcfg PORT 'JSON' / fstats PORT: the same for the front service defined in 0.1.
fcfg()   { curl -fsS -X POST "http://localhost:$1/config" -H 'Content-Type: application/json' -d "$2"; echo; }
fstats() { curl -fsS "http://localhost:$1/stats"; echo; }
# faults PORT 'JSON' sets sdm proxy faults on its admin port; unfault PORT clears them.
faults()  { curl -fsS -X POST "http://localhost:$1/faults" -H 'Content-Type: application/json' -d "$2"; echo; }
unfault() { curl -fsS -X DELETE "http://localhost:$1/faults"; echo; }
# One summary line from `sdm load http --report json` output: sent ok_2xx dropped achieved_rps p50 p90 p99 p999 max
summ() { jq -r '[.sent,.ok_2xx,.dropped_client,.achieved_rps,.latency_ms.p50,.latency_ms.p90,.latency_ms.p99,.latency_ms.p999,.latency_ms.max]|@tsv' "$1"; }
# Background process bookkeeping so cleanup is one command.
bg()   { "$@" & echo $! >> /tmp/m11.pids; }
cleanup_procs() { [ -f /tmp/m11.pids ] && xargs kill < /tmp/m11.pids 2>/dev/null; rm -f /tmp/m11.pids; }
# psql inside the Postgres container (labs 6, 8, 9).
PG="docker compose -f infra/compose/postgres.yml"
psqlx() { $PG exec -T postgres psql -v ON_ERROR_STOP=1 -U app app "$@"; }
```

Notes that apply to every lab:

* **Validity checks for every load run.** `dropped_client` is 0, `achieved_rps` is within 2% of the target, and the generator uses well under one core. If a check fails the run says nothing about the server; fix the harness and rerun. `sdm load http` is open-loop, so a slow server produces queueing in the *latency numbers* rather than slowing the offered rate.
* `sdm load http --report json` prints its final report to stdout; `--out FILE` writes per-interval JSON-lines. The field names used here (`.ok_2xx`, `.sent`, `.status_counts`, `.errors`, `.latency_ms.p99`, `.achieved_rps`, `.dropped_client`) are those of `tools/CONTRACT.md`. If your build nests them differently, adapt the `jq` in the helpers once.
* **Backend behaviour caveats to confirm once.** Run `cfg 9000 '{"latency_ms":{"dist":"const","mean":50}}'` against a started backend, then `curl -s -w '%{time_total}\n' localhost:9000/` and confirm `latency_ms` applies to `GET /`. If it applies only to `/work`, use `/work?ms=N` instead and set `UPSTREAM_PATH` for `front`. Also confirm whether `error_rate` applies to `GET /`. `sdm sim` and `sdm load` are the only tools whose statistics you should trust blindly; for everything else, check the counters.
* Ports used throughout: leaf backends 9000 and 9002; `front` 9001; proxy listen 9100 and admin 9190; HAProxy stack 8080 (balancer) and 8404 (stats); Postgres 5432. Seeds: every generator and simulator call passes an explicit `--seed`, listed per lab. The load generator and backend use real clocks, so repeat timing runs three times and report the spread.
* Data volume guidance is given where data size matters (labs 6, 8, 9): a **quick path** (about 1M rows, minutes) and a **full path** (20M-100M rows, tens of minutes to hours, 3-15 GB of disk). Do the quick path first; do the full path at least once for lab 8 because the shape at depth is the point.
* Compose stacks used: `infra/compose/postgres.yml` (labs 6, 8, 9) and, optionally, `infra/compose/observability.yml` (Prometheus 9090, Grafana 3000, Jaeger 16686) if you want dashboards. Everything else runs as host processes (`sdm backend`, `sdm proxy`, your own service) so that you can kill them with a signal.

### 0.1 The `front` service (you implement it once; labs 1-5 and 11 use it)

Cross-boundary mechanisms live in the caller, so the labs need a small configurable caller. `sdm backend` is a leaf only (it cannot call anything). Implement a service called **front** in any language to this behaviour contract. Start it with environment variables `PORT`, `UPSTREAM` (a base URL such as `http://localhost:9000`) and optional `UPSTREAM_PATH` (default `/`).

| Endpoint | Behaviour |
|---|---|
| `GET /inproc?n=N` | Performs N calls of an in-process function `lookup(i)` (a hash-map lookup of a 200-byte value plus formatting a short string; no I/O). Returns 200 `{"n":N}`. The baseline for the cost of a call with no boundary. |
| `GET /chain?n=N` | N **sequential** HTTP GETs to `{UPSTREAM}{UPSTREAM_PATH}` over keep-alive connections (pooled). 200 if every response was 2xx, else 502. |
| `GET /fan?n=N` | N **concurrent** HTTP GETs to the same URL; returns when all have completed. 200 if all 2xx, else 502. |
| `GET /call` | One logical operation: up to `attempts` attempts at one upstream GET under the policy below. 200 if an attempt returned 2xx; 502 if all attempts failed; 503 if rejected locally (breaker open, bulkhead full, accept queue full); 504 if the per-attempt timeout fired on the last attempt. |
| `GET /local?ms=N` | Occupies a worker for N ms (sleep), returns 200. Shares the worker pool with every other endpoint. Stands in for unrelated traffic that should survive a dependency failure. |
| `GET /health` | 200 always. |
| `GET /stats` | JSON counters: `inbound, attempts_out, ok, fail_502, rejected_503, timeout_504, in_flight, breaker_state` (`closed|open|half_open`). `POST /stats/reset` zeroes the counters. |
| `POST /config` | JSON, any subset of the keys below, applied at runtime. The same keys are read from upper-case environment variables at start. |

| Config key | Default | Meaning |
|---|---|---|
| `workers` | 64 | fixed worker pool shared by all request-handling endpoints; a request holds a worker for its whole duration (a handler blocked on an upstream call keeps its worker) |
| `accept_queue` | 128 | requests waiting for a worker; when full, reply 503 at once |
| `attempts` | 1 | maximum upstream attempts per `/call` (1 = no retries) |
| `timeout_ms` | 1000 | per-attempt timeout (connect plus response) |
| `backoff` | `"none"` | `none` or `full_jitter` (sleep `uniform(0, min(cap, base*2^n))` between attempts) |
| `backoff_base_ms`, `backoff_cap_ms` | 50, 2000 | backoff parameters |
| `retry_budget_pct` | 0 (off) | retries may not exceed this percent of first attempts over a sliding 10 s window |
| `max_inflight_upstream` | 0 (off) | bulkhead: at most N concurrent upstream attempts; the (N+1)th is rejected at once with 503 (no queueing) |
| `breaker` | `{"enabled":false}` | `{"enabled":true,"window":20,"min_calls":10,"failure_ratio":0.5,"open_ms":5000}`: timeouts and 5xx count as failures; while open it rejects with 503 and does not retry; after `open_ms` one probe goes through (half-open) |

Acceptance check for `front` (run before lab 1):

```sh
cd /tmp && mkdir -p m11 && cd m11
bg sdm backend --port 9000 --name leaf              # leaf
# start your front on PORT=9001 UPSTREAM=http://localhost:9000, then:
sdm util wait-http http://localhost:9001/health --timeout 30s
curl -s localhost:9001/chain?n=3 -o /dev/null -w '%{http_code}\n'      # 200
curl -s localhost:9001/fan?n=3   -o /dev/null -w '%{http_code}\n'      # 200
cfg 9000 '{"error_rate":1.0}'
curl -s localhost:9001/chain?n=3 -o /dev/null -w '%{http_code}\n'      # 502
curl -s localhost:9001/call      -o /dev/null -w '%{http_code}\n'      # 502
cfg 9000 '{"error_rate":0}'
fstats 9001                                                            # inbound, attempts_out counted
```

---

## Lab 1: Price the boundary (in-process versus loopback versus proxied)

**Goal.** Measure what crossing a boundary adds to a call, on your machine, and fill in the lesson's section 2 price table with your own numbers.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab1 && cd /tmp/m11/lab1
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":0},"error_rate":0}'
bg sdm proxy --listen :9100 --upstream 127.0.0.1:9000 --admin :9190
# front on 9001 talking directly to the leaf; front on 9003 talking through the proxy:
#   PORT=9001 UPSTREAM=http://localhost:9000    PORT=9003 UPSTREAM=http://localhost:9100
sdm util wait-http http://localhost:9001/health --timeout 30s
sdm util wait-http http://localhost:9003/health --timeout 30s
```

**Tasks.**

1. Calibrate the generator: `sdm load http --url http://localhost:9000/ --rps 200 --duration 30s --warmup 5s --report json > leaf.json; summ leaf.json`. This is the floor: one loopback HTTP request to a no-op server.
2. In-process baseline: `sdm load http --url 'http://localhost:9001/inproc?n=100' --rps 200 --duration 30s --warmup 5s --report json > inproc100.json`. Compute the per-call cost: (p50 of `/inproc?n=100` minus p50 of `/inproc?n=0`) / 100.
3. Loopback chain: run `/chain?n=1`, `n=5` and `n=20` at 200 rps for 30 s each. Compute per-hop cost as the slope of p50 versus n (least squares over the three points, or just (p50(20) - p50(1)) / 19).
4. Proxied chain: repeat task 3 against port 9003 (front through `sdm proxy` with no faults) and compute the per-hop cost again. The difference is the cost of one extra process boundary in the path.
5. Inject latency on the proxy: `faults 9190 '{"latency_ms":0.5}'`, then `2`, then `10` (use `unfault 9190` between). For each setting run `/chain?n=5` at 100 rps for 30 s on port 9003. Fill a table: injected latency, p50, p99.
6. Write the arithmetic: for `n=5` hops, predicted p50 = baseline + 5 * injected, assuming the proxy delays each request once per hop. Compare with measured.

**What to measure.** `latency_ms.p50` and `p99` per configuration; per-hop cost (us); ratio of per-hop cost to the in-process per-call cost; `achieved_rps` for validity.

**Expected observations (hardware-dependent).**

* Leaf floor: p50 roughly 0.1-0.5 ms on loopback with keep-alive.
* `/inproc` per-call cost: tens to a few hundred nanoseconds (so `/inproc?n=100` is indistinguishable from `n=0` in p50; you may need `n=1000000` to see a difference; do that and report it). The shape: at least 3 orders of magnitude below a loopback hop.
* Loopback per-hop cost: roughly 50-300 us on a laptop; p50 grows close to linearly with n.
* The proxied chain costs roughly 1.5x to 3x the direct chain per hop (one more process, two more socket copies).
* With injected latency L, `/chain?n=5` p50 rises by about 5 x L (within 20%); the p99 rises by at least as much.

**Break it.** `faults 9190 '{"jitter_ms":5,"latency_ms":2}'` and then `faults 9190 '{"drop_rate":0.02}'`; run `/chain?n=5` at 100 rps for 60 s on 9003. Observe `status_counts` and `errors`. Predict first: with a 2% per-connection drop chance and 5 sequential hops per request, the share of failed requests is about 1 - 0.98^5 = 9.6% if each hop is an independent connection (less if keep-alive reuses connections: a drop happens once per connection lifetime). Record what you actually see and explain the difference.

**Reflection questions.**

1. At 5 hops and 0.5 ms each, how much of a 20 ms p99 budget did you spend on the boundary alone? What does this say about chatty service designs?
2. Why does the proxied path have a higher *tail* than the direct path even with no injected faults?
3. What stays the same between in-process and out-of-process, and what can never be made equal (atomicity, version skew)?

**Cleanup.** `unfault 9190; cleanup_procs` (also stop your front processes).

---

## Lab 2: Serial availability and tail amplification (fan-out)

**Goal.** Check two formulas against measurement: serial availability `a^n` and fan-out tail amplification `1 - 0.99^n`.

**Prerequisites / setup.** Lab 0.1 front, built and running on 9001 with `UPSTREAM=http://localhost:9000`.

```sh
mkdir -p /tmp/m11/lab2 && cd /tmp/m11/lab2
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"error_rate":0.001,"latency_ms":{"dist":"lognormal","mean":5,"p99_factor":6}}'
```

**Tasks.**

*Part A: serial availability.*

1. Measure the single-hop success rate: `sdm load http --url 'http://localhost:9001/chain?n=1' --rps 500 --duration 120s --warmup 5s --report json > a1.json`. Compute `ok_2xx / sent`. Expect about 0.999 (60k requests, about 60 failures; the binomial standard deviation is about 7.7 failures, so the measured rate is 0.999 plus or minus 0.0001).
2. Repeat for `n=5` at 500 rps for 300 s (150k requests, 750k leaf calls). Predicted failure share 1 - 0.999^5 = 0.499% (about 748 failures, standard deviation about 27).
3. Repeat for `n=10`. Predicted 1 - 0.999^10 = 0.995%.
4. Tabulate: n, predicted success, measured success, difference in standard deviations.

*Part B: fan-out tail.*

5. Set the leaf to a clean latency distribution: `cfg 9000 '{"error_rate":0,"latency_ms":{"dist":"lognormal","mean":5,"p99_factor":6}}'`.
6. Measure the leaf directly: `sdm load http --url http://localhost:9000/ --rps 300 --duration 60s --warmup 5s --report json > leaf.json`. Record `P99_leaf = .latency_ms.p99`.
7. Run `/fan?n=1`, `n=10`, `n=50` and `n=100` at 50 rps for 60 s each (`--concurrency 256` is enough; check `dropped_client` stays 0).
8. For each n, record the front's p50, p90, p99. Theory says the front's latency is the maximum of n leaf latencies, so front p50 is approximately the leaf's quantile `0.5^(1/n)`: n=10 gives the leaf's p93.3, n=50 the p98.6, n=100 the p99.3. The share of front requests slower than `P99_leaf` is `1 - 0.99^n`: 9.6% (n=10), 39.5% (n=50), 63.4% (n=100). So for n=100 the front's **p50 should already be above `P99_leaf`**.
9. Plot (or tabulate) fan-out n against front p50 / `P99_leaf`.

**What to measure.** Part A: failure counts, `status_counts{502}`. Part B: front p50/p90/p99, ratio to `P99_leaf`.

**Expected observations (hardware-dependent).** Part A: measured failure share within about 3 standard deviations of prediction. Part B: n=1 front p99 close to `P99_leaf` plus overhead; n=10 front p90 about equal to or slightly below `P99_leaf` (9.6% of requests exceed it); n=100 front p50 at or above `P99_leaf`. If your front's own concurrency overhead is large (a thread per call), the front's absolute numbers inflate; compare the *ratios* across n.

**Break it.** Make the leaf bimodal and hedge nothing: `cfg 9000 '{"latency_ms":{"dist":"bimodal","mean":5,"p99_factor":40}}'`, rerun `/fan?n=100`. Then fix the design instead of the leaf: re-run with `n=10` calls each fetching 10 items in a batch (implement a `GET /fan-batch?n=10` that issues 10 concurrent calls instead of 100 and compare latency). Observe how reducing the fan-out reduces the tail more than any speedup of the leaf.

**Reflection questions.**

1. What per-backend slow probability would a 100-way fan-out need for the request to be slow no more than 1% of the time? (Answer: about 0.01%, the leaf's p99.99.)
2. How does a client-side "hedged request" change the formula, and what load does it add?
3. Why does the serial-availability formula treat the five hops as independent, and when is that wrong (shared dependencies, correlated failures)?

**Cleanup.** `cleanup_procs`; stop front.

---

## Lab 3: Adding a hop at 80% utilization (queueing)

**Goal.** Verify that a new service adds queueing delay, not just network latency, by comparing `sdm sim queue` predictions with measurements against a single-server `sdm backend`.

**Prerequisites / setup.** No `front` needed; the load generator talks to the backend directly.

```sh
mkdir -p /tmp/m11/lab3 && cd /tmp/m11/lab3
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":10},"max_concurrent":1,"queue_len":10000,"error_rate":0}'
```

One server, constant 10 ms service time: service rate mu = 100 requests/s.

**Tasks.**

1. Predict with the simulator for utilization 0.5, 0.8, 0.9, 0.95:
   `sdm sim queue --arrival-rate 50 --service-rate 100 --servers 1 --service-dist const --duration 600s --seed 7` (then 80, 90, 95). Record mean wait and p99 wait.
2. For M/D/1 the mean wait has a closed form, rho / (2 (1 - rho)) x service time: 10 ms (rho 0.5), 20 ms (0.8), 45 ms (0.9), 95 ms (0.95). Check the simulator against it. For M/M/1 (`--service-dist exp`) the formula is rho / (1 - rho) x service time: 40 ms at rho 0.8. Run both and confirm.
3. Measure: `sdm load http --url http://localhost:9000/ --rps 50 --duration 120s --warmup 10s --report json > r50.json` (then 80, 90, 95). The sojourn time (what the client sees) is wait plus about 10 ms service.
4. Tabulate: utilization, simulated mean sojourn, measured p50, measured p99.
5. Now "add a hop": place a second identical server in series (a second backend on 9002 with the same config; your `front` with `attempts=1` forwarding `GET /call` to 9000 is not needed: just run the load at 9002 and 9000 separately and *add* the two measured latency distributions mentally, or use `sdm sim queue` twice). State the sum of mean sojourns at rho 0.8 for two stations in series (about 30 ms plus 30 ms per the const-service formula: 20 + 10 per station) and compare with the lesson's claim that a hop at 80% adds a multiple of its service time.

**What to measure.** Mean and p99 wait (simulated), p50/p99 sojourn (measured), `achieved_rps`.

**Expected observations (hardware-dependent).** Measured p50 at rho 0.5 about 12-16 ms; at rho 0.8, 25-40 ms; at rho 0.9, 50-90 ms; at rho 0.95, 100 ms or more and highly variable. The p99 at rho 0.9 is several times the p50. The shape (hockey stick) matters, not the exact numbers: each step from 0.5 to 0.95 multiplies the wait by far more than the utilization ratio. Sleep-based service time overshoots by 0.1-1 ms so the effective mu is slightly below 100/s; the measured curve sits slightly above the simulation.

**Break it.** Offer 105 requests/s (rho 1.05) for 60 s with `queue_len` still 10000 and watch `queue_depth` in `stats 9000` grow roughly 5 per second without bound while latency climbs linearly; then set `queue_len` to 20 (`cfg 9000 '{"queue_len":20}'`) and rerun: observe 503s (`status_counts`) and a bounded p99 of about 21 x 10 ms = 210 ms for accepted requests. Record both.

**Reflection questions.**

1. Why is "the new service only adds 1 ms of network" the wrong estimate when the service runs hot?
2. At what utilization would you alert on a synchronous dependency, and why before the cliff?
3. What does a bounded queue trade, and who must handle the 503?

**Cleanup.** `cleanup_procs`.

---

## Lab 4: Retry amplification and the retry budget

**Goal.** Reproduce the `(1+r)^d` multiplication on a failing dependency, then cap it with a retry budget and measure the difference.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab4 && cd /tmp/m11/lab4
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":50},"max_concurrent":10,"queue_len":200,"error_rate":0}'
# front on 9001 with UPSTREAM=http://localhost:9000, config:
fcfg 9001 '{"attempts":1,"timeout_ms":300,"workers":512,"accept_queue":512,"backoff":"none","retry_budget_pct":0}'
```

Leaf capacity: 10 concurrent x (1000/50) = 200 requests/s.

**Tasks.**

1. Steady state: `sdm load http --url http://localhost:9001/call --rps 150 --duration 60s --warmup 5s --report json > steady.json`. Success near 100%; `fstats 9001` shows `attempts_out` about equal to `inbound`.
2. Trigger: capacity drops to 100 requests/s (latency doubles) while offered load stays at 150. `fcfg 9001 '{"attempts":1}'` first (no retries). Run 60 s of load while `cfg 9000 '{"latency_ms":{"dist":"const","mean":100}}'` is applied from second 20 to second 50 (apply and restore with `sleep`). Record success ratio during the trigger, `rejected` and `served` from `stats 9000`.
3. Repeat with retries: `fcfg 9001 '{"attempts":3,"backoff":"none"}'`, `fstats 9001` after `POST /stats/reset`. Compute amplification = `attempts_out / inbound` over the run and the leaf's served-plus-rejected rate versus offered 150/s.
4. Repeat with backoff and a budget: `fcfg 9001 '{"attempts":3,"backoff":"full_jitter","backoff_base_ms":50,"backoff_cap_ms":500,"retry_budget_pct":10}'`.
5. Variant B (stale work): `cfg 9000 '{"queue_len":2000}'` and `timeout_ms` 300: the leaf now queues work for clients that already gave up. Repeat tasks 2 and 3 and compare time to recover after the trigger is removed (first second where success >= 99%; use `--interval 1s`).
6. Predict first, then tabulate: configuration, amplification, success ratio during trigger, recovery time.

**What to measure.** `attempts_out/inbound` (amplification), success ratio per second (from `--interval 1s` output), leaf `served` and `rejected`, time to recover.

**Expected observations (hardware-dependent).** Amplification: 1.0 without retries; during the trigger window 1.8-3.0 with 3 attempts and no budget (the ceiling is 3.0); at most about 1.1-1.15 with a 10% budget. Without retries, success during the trigger is bounded by capacity (roughly 100/150 = 67%, plus queue absorption); with retries and no budget, offered attempts rise above 300/s for the same 100/s capacity, and success is *not* better than without retries (usually worse), because retries are served from the same exhausted capacity. In variant B, recovery without a budget takes visibly longer than with a budget (seconds to tens of seconds): the queue holds stale requests. If your system does recover instantly in variant B, say so; metastability is not guaranteed by this configuration, amplification is.

**Break it.** Stack the retries across two layers: run two `front` instances in series (front-A with `attempts=3` calling front-B with `attempts=3` calling the leaf) and make the leaf return errors (`cfg 9000 '{"error_rate":1.0}'`). Predict the leaf's request count per user request (up to 9) and verify with `stats 9000` (`served` delta divided by user requests). Then set `attempts=1` on front-A and observe 3. Finally set the budget on front-B only and observe the cap.

**Reflection questions.**

1. Why does a retry budget express the limit as a percentage of first attempts and not as a count?
2. Which layer should retry in a three-layer chain, and why the one closest to the failing dependency or the one closest to the user? Defend a choice.
3. How would deadline propagation (a shared remaining budget header) change the stale-work problem?

**Cleanup.** `cleanup_procs`; stop fronts.

---

## Lab 5: Timeouts, bulkheads and a circuit breaker against a blackholed dependency

**Goal.** Show that a missing timeout turns a slow dependency into a total outage of the caller, then add timeout, bulkhead and breaker one at a time and measure how much unrelated traffic survives.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab5 && cd /tmp/m11/lab5
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":5},"error_rate":0}'
bg sdm proxy --listen :9100 --upstream 127.0.0.1:9000 --admin :9190
# front on 9001: UPSTREAM=http://localhost:9100
fcfg 9001 '{"workers":64,"accept_queue":128,"attempts":1,"timeout_ms":30000,"max_inflight_upstream":0,"breaker":{"enabled":false}}'
```

Two simultaneous traffic classes (run in two terminals, or background one with `&`): dependent traffic `GET /call` at 100 rps and unrelated traffic `GET /local?ms=5` at 100 rps.

**Tasks.**

1. Baseline 30 s of both classes; record both reports. Both p99 under 50 ms.
2. Blackhole the dependency: `faults 9190 '{"blackhole":true}'`. Run both classes for 40 s with `timeout_ms` 30000 (effectively none, as the client-side `--timeout 2s` will fire first on the load generator). Observe `/local` as well as `/call`. Predicted: Little's law gives in-flight = 100 rps x 30 s = 3000 for `/call`, far above 64 workers, so workers are exhausted after 64/100 = 0.64 s and `/local` starts failing too.
3. `unfault 9190`; set `timeout_ms` 200 (`fcfg 9001 '{"timeout_ms":200}'`); `faults 9190 '{"blackhole":true}'` again; rerun both classes. Predicted in-flight = 100 x 0.2 = 20 workers busy with doomed calls, 44 left: `/local` survives, `/call` fails with 504 at 200 ms.
4. Add the bulkhead: `fcfg 9001 '{"max_inflight_upstream":10}'`. Predicted: at most 10 doomed attempts at once, the rest rejected instantly with 503, `/call` mostly fails fast (sub-ms 503) and workers are almost all free.
5. Add the breaker: `fcfg 9001 '{"breaker":{"enabled":true,"window":20,"min_calls":10,"failure_ratio":0.5,"open_ms":5000}}'`. Predicted: after about 10-20 attempts the breaker opens, `/call` returns 503 in under 1 ms, `fstats 9001` shows `breaker_state: open`; every 5 s one probe is sent.
6. Recovery: `unfault 9190`. Measure time from fault removal to the first successful `/call` (bounded by `open_ms`, up to 5 s) and to a stable 100% success.
7. Table: configuration, `/local` success, `/call` p50/p99 and status mix, workers in use at steady state (`in_flight` from `fstats`).

**What to measure.** `/local` success ratio and p99; `/call` `status_counts`; `in_flight`; `breaker_state`; time to recover.

**Expected observations (hardware-dependent).** Task 2: `/local` p99 climbs to the generator timeout and its success drops well below 50% within a few seconds. Task 3: `/local` success at or near 100%, p99 under 50 ms, `/call` returns 504 at about 200 ms. Task 4: `/call` mixes 503 (instant) and 504 (200 ms, for the 10 admitted). Task 5: `/call` is almost all instant 503; p99 low. Recovery with the breaker takes up to `open_ms`; without it, near-immediate. This is the trade: a breaker converts "slow failure" into "fast failure" and delays recovery by its probe interval.

**Break it.** Replace the blackhole with a *slow* dependency (not dead): `unfault 9190; faults 9190 '{"latency_ms":150}'` with `timeout_ms` 200 and the breaker enabled, and retries `attempts=3`. Observe the breaker flapping (open, half-open, open) around the 200 ms threshold, and compare with `latency_ms` 250 (clearly over the timeout). Which is harder to defend against, and why? Also run the **corruption** variant: `unfault 9190; faults 9190 '{"corrupt_rate":0.01}'` and check whether your front treats a malformed response as a failure (it must: a 200 with a corrupted body that your code does not parse is a bug to find here).

**Reflection questions.**

1. Why is the right timeout derived from the dependency's measured p99.9 and the caller's deadline, not chosen round?
2. A bulkhead rejects instantly; a queue waits. When do you want each?
3. What does the breaker's state have to be keyed on in a multi-instance deployment (per instance, per dependency, per route)?

**Cleanup.** `unfault 9190; cleanup_procs`.

---

## Lab 6: Modular monolith with database-enforced boundaries

**Goal.** Turn one schema into four module-private schemas whose boundaries are enforced by database roles and verified by a SQL fitness function, then price the boundary: what you lose (joins) and what it costs to compose in the application.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab6 && cd /tmp/m11/lab6
docker compose -f infra/compose/postgres.yml up -d
sdm util wait-http http://localhost:5432 --timeout 5s || true   # Postgres is not HTTP; use pg_isready instead:
$PG exec -T postgres pg_isready -U app -d app
```

Data (quick path / full path). Quick path: 100k users, 20k products, 1M orders, 3M order items. Full path: 1M users, 200k products, 20M orders, 60M order items (about 10 GB with indexes; check free disk first).

```sh
# quick path (seeds fixed: 21..24)
sdm gen users       --count 100000  --seed 21 --format csv --out users.csv
sdm gen products    --count 20000   --seed 22 --format csv --out products.csv
sdm gen orders      --count 1000000 --users 100000 --user-skew zipf:1.1 --seed 23 --format csv --out orders.csv
sdm gen order-items --orders 1000000 --products 20000 --items-per-order mean:3 --product-skew zipf:1.1 --seed 24 --format csv --out items.csv
# full path: --count 1m / 200k / 20m, --orders 20m --products 200k
```

**Tasks.**

1. Create the four module schemas, one role per module and a published-interface schema (`catalog_api`) holding the only thing `orders` may read from `catalog`:

```sql
CREATE SCHEMA identity;
CREATE SCHEMA catalog;
CREATE SCHEMA orders;
CREATE SCHEMA billing;
CREATE SCHEMA catalog_api;

CREATE TABLE identity.users (
  id bigint PRIMARY KEY, username text NOT NULL, email text NOT NULL UNIQUE,
  country text, plan text NOT NULL, created_at timestamptz NOT NULL,
  last_login_at timestamptz, is_active boolean NOT NULL);
CREATE TABLE catalog.products (
  id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category text NOT NULL,
  price_cents bigint NOT NULL, currency text NOT NULL, stock integer NOT NULL, created_at timestamptz NOT NULL);
CREATE TABLE orders.orders (
  id bigint PRIMARY KEY, user_id bigint NOT NULL, status text NOT NULL,
  total_cents bigint NOT NULL, currency text NOT NULL, created_at timestamptz NOT NULL);
CREATE TABLE orders.order_items (
  order_id bigint NOT NULL, line_no integer NOT NULL, product_id bigint NOT NULL,
  quantity integer NOT NULL, unit_price_cents bigint NOT NULL, PRIMARY KEY (order_id, line_no));
CREATE TABLE billing.payments (
  id bigserial PRIMARY KEY, order_id bigint NOT NULL UNIQUE, amount_cents bigint NOT NULL,
  state text NOT NULL, created_at timestamptz NOT NULL DEFAULT now());

CREATE VIEW catalog_api.product_titles AS SELECT id, title, price_cents FROM catalog.products;

CREATE ROLE identity_app LOGIN;
CREATE ROLE catalog_app LOGIN;
CREATE ROLE orders_app LOGIN;
CREATE ROLE billing_app LOGIN;

GRANT USAGE ON SCHEMA identity TO identity_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA identity TO identity_app;
GRANT USAGE ON SCHEMA catalog TO catalog_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA catalog TO catalog_app;
GRANT USAGE ON SCHEMA orders TO orders_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA orders TO orders_app;
GRANT USAGE ON SCHEMA billing TO billing_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA billing TO billing_app;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA billing TO billing_app;
GRANT USAGE ON SCHEMA catalog_api TO orders_app;
GRANT SELECT ON catalog_api.product_titles TO orders_app;
```

   Save as `schema.sql` and run `psqlx < schema.sql`. (The view runs with its owner's rights, so `orders_app` can read the published columns without any right on `catalog.products`. That is the database version of a published interface.)

2. Load the data. For each file: `psqlx -c "\copy identity.users FROM STDIN WITH (FORMAT csv, HEADER true)" < users.csv` (and likewise `catalog.products`, `orders.orders`, `orders.order_items`). Check the header assumption with `head -2` first; the column order is fixed by `tools/CONTRACT.md`. Then `psqlx -c "ANALYZE"`.
3. Write the **fitness function** as a query that must return zero rows (save as `check.sql`):

```sql
SELECT r.rolname, n.nspname, c.relname, p.priv
FROM pg_roles AS r
CROSS JOIN pg_class AS c
JOIN pg_namespace AS n ON n.oid = c.relnamespace
CROSS JOIN (VALUES ('SELECT'), ('INSERT'), ('UPDATE'), ('DELETE')) AS p(priv)
WHERE r.rolname IN ('identity_app', 'catalog_app', 'orders_app', 'billing_app')
  AND n.nspname IN ('identity', 'catalog', 'orders', 'billing')
  AND c.relkind IN ('r', 'p', 'v', 'm')
  AND n.nspname <> replace(r.rolname, '_app', '')
  AND has_table_privilege(r.oid, c.oid, p.priv);

SELECT con.conname, con.conrelid::regclass AS from_table, con.confrelid::regclass AS to_table
FROM pg_constraint AS con
JOIN pg_class AS a ON a.oid = con.conrelid
JOIN pg_class AS b ON b.oid = con.confrelid
WHERE con.contype = 'f' AND a.relnamespace <> b.relnamespace;
```

   The first query lists every (role, table, privilege) that crosses a module boundary; the second lists foreign keys that cross schemas. Both return 0 rows now. Run `psqlx < check.sql` and put it in CI as a failing check if either returns rows.
4. Prove enforcement from the role's point of view: `$PG exec -T postgres psql -U orders_app -d app -c "SELECT count(*) FROM catalog.products"` must fail with `permission denied for schema catalog`; `... -c "SELECT count(*) FROM catalog_api.product_titles"` must succeed.
5. Price the seam. Two pgbench scripts (copy them into the container with `$PG cp FILE postgres:/tmp/FILE`):

```sql
-- join.pgb : what the shared schema allowed (run as the superuser app)
\set oid random(1, 1000000)
SELECT l.line_no, p.title, l.quantity
FROM orders.order_items AS l JOIN catalog.products AS p ON p.id = l.product_id
WHERE l.order_id = :oid;
```

```sql
-- seam.pgb : two statements, as the application must do it through the published view
\set oid random(1, 1000000)
\set p1 random(1, 20000)
\set p2 random(1, 20000)
\set p3 random(1, 20000)
SELECT line_no, product_id, quantity FROM orders.order_items WHERE order_id = :oid;
SELECT id, title FROM catalog_api.product_titles WHERE id IN (:p1, :p2, :p3);
```

   (`seam.pgb` emulates the application-side composition: pgbench cannot carry values between statements, so the three product ids are random; the cost being measured is the extra round trip and the second index lookup, not the result.) Run each for 60 s at 8 clients: `$PG exec -T postgres pgbench -U app -n -c 8 -j 4 -T 60 -f /tmp/join.pgb app` and the same with `-U orders_app -f /tmp/seam.pgb`. Record `tps` and `latency average`.
6. Co-change analysis (optional, any repo of yours with at least 200 commits): count for each pair of top-level directories the commits that touch both: `git log --name-only --pretty=format:'--' | awk` is enough. Directories that co-change in more than about 30% of commits are one module, not two.

**What to measure.** Rows returned by the fitness queries; error messages from forbidden reads; pgbench `tps` and average latency for `join.pgb` versus `seam.pgb`; cross-schema FK count.

**Expected observations (hardware-dependent).** Fitness queries: 0 rows. Forbidden read: `permission denied`. The seam script runs at roughly 0.4x-0.9x the tps of the join script (two round trips of 50-150 us each plus a second lookup versus one statement); average latency about 1.2x-2.5x higher, still well under 2 ms on loopback. The gap is small in absolute terms and would be 1-2 orders of magnitude larger across a real network. You paid a small, bounded, measurable price for a boundary that tools can enforce.

**Break it.** Simulate the "just this once" shortcut: `psqlx -c "GRANT SELECT ON catalog.products TO orders_app"`. Rerun `check.sql`: it must now return one row (`orders_app`, `catalog`, `products`, `SELECT`). Then add `ALTER TABLE orders.order_items ADD CONSTRAINT fk_product FOREIGN KEY (product_id) REFERENCES catalog.products (id)` (needs table privileges: run it as `app`) and observe the second query report the cross-schema foreign key and what an insert into `orders.order_items` for a missing product does (the FK check reads `catalog.products` inside the orders transaction). Describe what each shortcut would cost you the day you extract `catalog` to its own database. Revert both: `REVOKE SELECT ON catalog.products FROM orders_app; ALTER TABLE orders.order_items DROP CONSTRAINT fk_product`.

**Reflection questions.**

1. What properties does a database-enforced boundary have that a package-visibility rule in application code does not?
2. Which referential guarantees did you give up by having no cross-module foreign key, and how will the application detect an order line with a dangling product id?
3. The `catalog_api` view is a contract. What is its versioning story (expand/contract on a view)?

**Cleanup.** `docker compose -f infra/compose/postgres.yml down -v` (removes the data volume).

---

## Lab 7: Strangler facade with a percentage split and instant rollback

**Goal.** Route a path to a "new service" gradually through a facade, measure the cost of the facade, and exercise rollback under a failing new service.

**Prerequisites / setup.** Two `sdm backend` stand-ins: `old` (the monolith) and `new` (the extracted service). A private HAProxy container in front (do not edit the repo's `infra/haproxy/haproxy.cfg`; that file belongs to the four-backend balancing stack on port 8080). Docker Desktop reaches host processes at `host.docker.internal`.

```sh
mkdir -p /tmp/m11/lab7 && cd /tmp/m11/lab7
bg sdm backend --port 9201 --name old
bg sdm backend --port 9202 --name new
cfg 9201 '{"latency_ms":{"dist":"const","mean":5}}'
cfg 9202 '{"latency_ms":{"dist":"const","mean":5}}'
cat > haproxy.cfg <<'EOF'
global
    maxconn 4000
defaults
    mode http
    timeout connect 1s
    timeout client  10s
    timeout server  10s
    retries 0
frontend fe
    bind :8090
    acl is_pay path_beg /payments
    acl pct    rand(100) lt 10
    use_backend be_new if is_pay pct
    default_backend be_old
backend be_old
    server old host.docker.internal:9201
backend be_new
    server new host.docker.internal:9202
EOF
docker run --rm -v "$PWD/haproxy.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro" haproxy:2.9 haproxy -c -f /usr/local/etc/haproxy/haproxy.cfg
docker run -d --name sdm-strangler -p 8090:8090 -v "$PWD/haproxy.cfg:/usr/local/etc/haproxy/haproxy.cfg:ro" haproxy:2.9
printf '/payments/1\n/payments/2\n/payments/3\n/orders/1\n' > paths.txt
```

If `rand(100) lt 10` is rejected by your HAProxy build, check the HAProxy 2.9 configuration manual for the integer-match syntax (`acl pct rand(100) -m int lt 10` is equivalent in intent) and record which form you needed.

**Tasks.**

1. Baseline through the facade at 0% (set the ACL to `lt 0`, or point `be_new` nowhere): `sdm load http --url http://localhost:8090 --path-file paths.txt --rps 300 --duration 30s --warmup 5s --report json > pct0.json` and the same directly against `old` (`--url http://localhost:9201`). The difference in p50/p99 is the cost of the facade.
2. At each of 10%, 50%, 100%: edit the `lt` constant, `docker kill -s HUP sdm-strangler` (HAProxy reloads on SIGHUP in the official image's master-worker mode; if your image does not, `docker restart sdm-strangler`), and run the same load. Count the split from the two backends' counters: `stats 9201` and `stats 9202` (`served`); `/orders/*` must always go to `old`.
3. Check the split precision: with 10% of three out of four paths (75% of traffic is `/payments`), `new` should get about 7.5% of all requests. Compute the expected and observed shares and the binomial standard deviation for 9000 requests.
4. Rollback: at 50%, while load is running (`--rps 300 --duration 60s --interval 1s`), set the constant to `lt 0` and reload. Measure the number of failed requests during the switch (`status_counts`, `errors{reset}`), which should be 0 for a graceful reload.
5. Parity check (the contract-test idea in miniature): `curl -si localhost:8090/payments/1 | head -20` and compare headers from both backends (`X-Backend`). In a real extraction the same suite must pass against both; here confirm the facade does not alter status or body.

**What to measure.** Facade overhead (p50/p99 delta), observed versus configured split, failures during reload.

**Expected observations (hardware-dependent).** Facade overhead roughly 0.1-0.5 ms at p50 on loopback via Docker Desktop (the path crosses the VM boundary; expect more than on Linux). Observed split within 3 standard deviations of the configured percentage times the share of matching paths. Reload: 0 failures with the master-worker reload (old workers drain). If you see resets, record the HAProxy version and the reload method.

**Break it.** Make the new service bad: `cfg 9202 '{"error_rate":0.5}'` at 20% routing. Predict the user-visible error rate (0.75 x 0.2 x 0.5 = 7.5% of all requests if all traffic is the mixed path set). Observe it, then roll back with `lt 0` and measure time-to-clean (seconds until errors reach 0). Then try `retries 1` with `option redispatch` in the `defaults` block and see how a retry hides the problem from the client but does not help when the same request is not idempotent: write down which of your real endpoints may never be retried at a facade.

**Reflection questions.**

1. What are the exit criteria that tell you the new service should take 100%, and what is the *kill* criterion (the lesson's "kill criteria") that sends you back?
2. What does the facade add to the failure model (a new single point of failure, double timeouts)?
3. Where would you route by percentage per user (sticky) instead of per request, and why does it matter for read-your-writes?

**Cleanup.** `docker rm -f sdm-strangler; cleanup_procs`.

---

## Lab 8: Pagination at scale (offset versus keyset)

**Goal.** Measure how offset cost grows with depth, show that keyset stays flat, and demonstrate duplicate rows under concurrent writes with offset.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab8 && cd /tmp/m11/lab8
docker compose -f infra/compose/postgres.yml up -d
$PG exec -T postgres pg_isready -U app -d app
# quick path: 1M rows. full path: 20M (or up to 100M if you have 40 GB of disk).
sdm gen orders --count 1000000 --users 100000 --user-skew zipf:1.1 --seed 11 --format csv --out orders.csv
# full path: sdm gen orders --count 20m --users 1000000 --user-skew zipf:1.1 --seed 11 --format csv --out orders.csv
psqlx -c "CREATE TABLE orders (id bigint PRIMARY KEY, user_id bigint NOT NULL, status text NOT NULL, total_cents bigint NOT NULL, currency text NOT NULL, created_at timestamptz NOT NULL)"
psqlx -c "\copy orders FROM STDIN WITH (FORMAT csv, HEADER true)" < orders.csv
psqlx -c "CREATE INDEX orders_created_id ON orders (created_at DESC, id DESC)"
psqlx -c "ANALYZE orders"
psqlx -c "SELECT count(*), min(created_at), max(created_at), pg_size_pretty(pg_total_relation_size('orders')) FROM orders"
```

**Tasks.**

1. Offset cost by depth, with the plan. Offsets for the quick path: 1, 1000, 100000, 400000 (full path add 10000000). For each:

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT id, created_at, total_cents FROM orders
ORDER BY created_at DESC, id DESC LIMIT 50 OFFSET 400000;
```

   Record execution time, `Buffers: shared hit/read`, and the number of rows the scan node produced (compare "actual rows" at the index scan with the 50 returned).
2. Keyset at the same logical depth: take the last row of the offset page just before (`SELECT id, created_at FROM orders ORDER BY created_at DESC, id DESC LIMIT 1 OFFSET 399999`), then:

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT id, created_at, total_cents FROM orders
WHERE (created_at, id) < ('2024-05-01T00:00:00Z', 123456)   -- substitute the values from the row above
ORDER BY created_at DESC, id DESC LIMIT 50;
```

   Record execution time and buffers. Confirm the plan is an index scan with `Index Cond: (ROW(created_at, id) < ROW(...))`.
3. Throughput under concurrency with `pgbench` (copy the scripts in with `$PG cp`):

```sql
-- offset.pgb
\set off random(0, 400000)
SELECT id, created_at, total_cents FROM orders ORDER BY created_at DESC, id DESC LIMIT 50 OFFSET :off;
```

```sql
-- keyset.pgb
\set rid random(1, 1000000)
SELECT id, created_at, total_cents FROM orders
WHERE (created_at, id) < (SELECT created_at, id FROM orders WHERE id = :rid)
ORDER BY created_at DESC, id DESC LIMIT 50;
```

   (Full path: use `random(1, 20000000)`.) Run `$PG exec -T postgres pgbench -U app -n -c 8 -j 4 -T 60 -f /tmp/offset.pgb app` and the keyset one; record `tps` and `latency average`.
4. Duplicates under writes. In one psql session read page 1 and page 2 by offset:

```sql
SELECT id FROM orders ORDER BY created_at DESC, id DESC LIMIT 5 OFFSET 0;   -- page 1
```

   Then, from a second session, insert 3 newer rows:

```sql
INSERT INTO orders (id, user_id, status, total_cents, currency, created_at)
SELECT 900000000 + g, 1, 'paid', 100, 'USD', now() + (g || ' seconds')::interval
FROM generate_series(1, 3) AS g;
```

   Back in the first session fetch page 2 with `OFFSET 5`: the last 3 ids of page 1 reappear at the top of page 2. Now repeat with keyset: page 1, insert 3 newer rows, page 2 is `WHERE (created_at, id) < (last row of page 1)`: no duplicates (and the new rows are correctly not shown, they are "behind" the cursor). Note `now() + g seconds` guarantees the new rows sort newer than any generated row whose timestamps are in the past; if your generated data extends into the future, adjust.
5. Sort-order trap: show that `ORDER BY created_at DESC` *without* the `id` tiebreaker can repeat or skip rows when timestamps tie (find a pair of rows with the same `created_at`: `SELECT created_at, count(*) FROM orders GROUP BY 1 HAVING count(*) > 1 LIMIT 5`; if the generator makes all timestamps unique, create ties with `UPDATE orders SET created_at = created_at WHERE false` is useless: instead insert 5 rows with identical `created_at` and page through with `LIMIT 2`).

**What to measure.** Execution time and buffers per offset; `tps` and average latency for both pgbench scripts; count of duplicated ids between pages.

**Expected observations (hardware-dependent).** Quick path: offset 1 is under 1 ms; offset 400,000 takes tens to a few hundred milliseconds (the index scan returns about 400,050 rows and heap-fetches each, `actual rows` at the scan roughly 400,050); keyset is flat: under about 2 ms at every depth. Full path: offset 10,000,000 takes seconds to tens of seconds; keyset the same 1-2 ms. pgbench: offset script tps 1-2 orders of magnitude lower than keyset. Duplicates: exactly 3 repeated ids with offset; 0 with keyset. Latency versus depth is roughly linear for offset and flat for keyset: plot it (even as a table with 5-6 depths).

**Break it.** Create the mixed-direction trap: `ORDER BY created_at DESC, id ASC` with the row-value predicate `(created_at, id) < (...)`. Show it returns wrong pages (skips rows with equal `created_at` and lower `id`), then write the correct expanded predicate `created_at < $1 OR (created_at = $1 AND id > $2)` and show it works but check its plan: does it use the `(created_at DESC, id DESC)` index well? (Usually no; the right fix is an index matching the order, `(created_at DESC, id ASC)`. Create it and re-check.) Also drop the index (`DROP INDEX orders_created_id`) and run both queries: observe offset and keyset both degrade to a full sort, and the page size cap becomes a safety limit.

**Reflection questions.**

1. What contract would you publish for `page_size` (maximum, default) and why?
2. A product manager asks for "jump to page 4,000". What are your options and what does each cost?
3. What must an opaque cursor contain so you can change the sort key next year without a breaking change?

**Cleanup.** `docker compose -f infra/compose/postgres.yml down -v`; `rm -f orders.csv`.

---

## Lab 9: Idempotent POST under failure

**Goal.** Implement a payments endpoint whose retries are safe, and prove it with a replay harness and injected failures.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab9 && cd /tmp/m11/lab9
docker compose -f infra/compose/postgres.yml up -d
psqlx <<'SQL'
CREATE TABLE payments (
  id           bigserial PRIMARY KEY,
  tenant       text   NOT NULL,
  idem_key     text   NOT NULL,
  fingerprint  text   NOT NULL,
  amount_cents bigint NOT NULL CHECK (amount_cents > 0),
  state        text   NOT NULL CHECK (state IN ('in_flight', 'done')),
  response_status integer,
  response_body   text,
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tenant, idem_key)
);
SQL
```

Write a service (any language, port 9001) with this behaviour contract. `POST /payments` with header `Idempotency-Key`, header `X-Tenant: acme`, JSON body `{"order_id":123,"amount_cents":4999}`:

| Situation | Response |
|---|---|
| first request for `(tenant, key)` | execute: insert the row as `in_flight`, perform the effect (simulated by a 20 ms sleep), mark `done` and store the response, in one transaction with the effect; `201` with body `{"payment_id":N,"status":"captured"}` |
| replay: same key, same body, `done` | the stored status and body, byte for byte, plus header `Idempotent-Replayed: true` |
| same key, different body | `422` `{"code":"idempotency_key_reuse"}` |
| same key while the first is `in_flight` | `409` with `Retry-After: 1` |
| missing `Idempotency-Key` | `400` |
| test hook: header `X-Test-Crash-After-Commit: 1` | commit the effect and the stored response, then close the connection without replying |

**Tasks.**

1. Correctness. Fire the same request 1000 times concurrently at one key: `printf '{"order_id":1,"amount_cents":4999}' > body.json; sdm load http --url http://localhost:9001/payments --method POST --body-file body.json --header "Idempotency-Key: k-0001" --header "X-Tenant: acme" --header "Content-Type: application/json" --rps 500 --duration 3s --report json > same.json`. Check `status_counts` (one 201, the replays 201 or 409), then in SQL: `SELECT count(*) FROM payments WHERE idem_key = 'k-0001'` must be 1.
2. Fingerprint check: same key, body with `amount_cents` 5000: expect 422; payments row count unchanged.
3. Tenant scoping: same key with `X-Tenant: globex`: a new payment (two rows total, distinct tenants).
4. Lost response: `bg sdm proxy --listen :9100 --upstream 127.0.0.1:9001 --admin :9190`. Write a retrying client in shell:

```sh
send() {  # send KEY: retry until a 2xx is seen, at most 10 attempts, 1 s per attempt
  i=0
  while [ $i -lt 10 ]; do
    code=$(curl -s -o /dev/null -m 1 -w '%{http_code}' -X POST http://localhost:9100/payments \
      -H "Idempotency-Key: $1" -H 'X-Tenant: acme' -H 'Content-Type: application/json' -d @body.json)
    case "$code" in 2*) return 0;; esac
    i=$((i+1)); sleep 0.1
  done
  return 1
}
faults 9190 '{"drop_rate":0.3}'
for n in $(seq 1 500); do send "lost-$n" || echo "gave up on lost-$n"; done
unfault 9190
```

   Then verify in SQL: `SELECT count(*) FROM payments WHERE idem_key LIKE 'lost-%'` equals the number of keys sent (500 minus any "gave up" lines, but never more than 500), and `SELECT idem_key FROM payments GROUP BY tenant, idem_key HAVING count(*) > 1` returns no rows (the unique constraint makes it impossible; this check is the audit).
5. Crash after commit: for 20 keys, send once with `-H 'X-Test-Crash-After-Commit: 1'` (the client sees a connection error), then retry without the header; the retry must return the *original* `payment_id` with `Idempotent-Replayed: true`. Verify 20 rows, not 40.
6. Stuck `in_flight`: kill your service with SIGKILL mid-request (use a 2 s sleep via a test hook) and restart it. The row is stuck `in_flight` if you did not make the effect and the mark atomic; show that your design either (a) cannot get stuck because the whole thing is one transaction, or (b) has a lease timeout and recovery. Record which and why.

**What to measure.** `payments` row count per key; status mix; `Idempotent-Replayed` header presence; latency of replay versus first execution; storage per key (`SELECT pg_size_pretty(pg_total_relation_size('payments'))` divided by rows).

**Expected observations.** Exactly one row per key in every scenario. In task 1, the status mix is dominated by replays (201 with the replay header) and a few 409 during the 20 ms window; no 5xx. Task 4: some `gave up` lines are possible but rare (a key fails only if 10 attempts all drop, probability about 0.3^10, which is about 6 in a million; seeing one means your retry loop or timeouts are wrong). Replay latency is lower than first execution (no 20 ms sleep).

**Break it.** Remove the unique constraint (`ALTER TABLE payments DROP CONSTRAINT payments_tenant_idem_key_key`) and implement the check as read-then-insert in application code. Rerun task 1 at 500 rps. Count duplicate rows: `SELECT count(*) FROM payments WHERE idem_key = 'k-0001'` (greater than 1 under concurrency). Restore the constraint (`DELETE` duplicates first, keep the lowest id) and note why the constraint, not application logic, is the correctness mechanism.

**Reflection questions.**

1. How long must you keep keys, and what does that cost at 500 payments/s? (Compute rows per day and bytes per day from your measured bytes per row.)
2. A payment service forwards to an external processor. Where does the idempotency key for the processor come from, and what is the failure window that remains?
3. Why store the response and not just "seen"?

**Cleanup.** `docker compose -f infra/compose/postgres.yml down -v; cleanup_procs`.

---

## Lab 10: Compatibility classification and version skew

**Goal.** Classify API changes as backward-compatible, forward-compatible, both or breaking by demonstrating each with a concrete failing client, then reproduce a rolling-deploy skew failure and fix it with expand/contract.

**Prerequisites / setup.** Only `curl`, `jq` and a tiny HTTP server of your choice that serves a JSON file per path (any language; or `python3 -m http.server` is acceptable here because the server is not the subject). No Compose stack.

```sh
mkdir -p /tmp/m11/lab10/{v1,v2} && cd /tmp/m11/lab10
```

**Tasks.**

1. Write the **v1 client** as a shell function that reads a response and fails (non-zero exit) when it cannot handle it. It uses only the fields it needs and has the strictness of a typical generated client:

```sh
client_v1() {   # reads JSON on stdin; needs id (number), status (one of: new, paid, shipped)
  jq -e '(.id | type) == "number"
         and (.status | IN("new","paid","shipped"))' >/dev/null
}
```

2. For each change below, write the v1 response and the v2 response as files, run `client_v1 < v2/file.json`, and fill the table (change, who breaks: old client with new server (backward compatibility of the server), new client with old server (forward), both, neither). Justify each with the failing command or a statement that none fails.

| # | Change from v1 to v2 |
|---|---|
| 1 | add optional field `currency` to the response |
| 2 | remove field `status` |
| 3 | add enum value `on_hold` to `status` |
| 4 | change `id` from number to string |
| 5 | rename `status` to `state` |
| 6 | add a new **required** request field `shipping_method` to `POST /orders` |
| 7 | tighten validation: `quantity` max from 1000 to 100 |
| 8 | change default `page_size` from 50 to 20 |
| 9 | move the endpoint from `/orders/{id}` to `/v2/orders/{id}` with the old path left responding |
| 10 | a numeric field changes unit from dollars to cents, name unchanged |

3. Rolling deploy skew. Run two server processes serving the same path: v1 on port 9301 (responses without `on_hold`) and v2 on port 9302 (a response that sometimes contains `"status":"on_hold"`). Emulate a balancer that alternates: `for i in $(seq 1 100); do p=$((9301 + i % 2)); curl -s localhost:$p/orders/1 | client_v1 || echo "client failure on $p"; done`. Count failures (50, all from the v2 server, for a v2 that always emits `on_hold`). That is "new server, old client" skew, and it is the common one during a rollout.
4. Fix it with expand/contract: (a) *expand*: v2 server emits `on_hold` only to clients that send `X-Api-Features: on_hold` and otherwise maps it to a documented existing value; (b) migrate the client to a tolerant reader (`.status` treated as an open set: unknown values map to a safe default); (c) *contract*: once every client is on the tolerant version, drop the mapping. Implement (a) and (b), rerun task 3, and show 0 failures.
5. Write down for each of the 10 changes the safe rollout order (server first, client first, or both behind a flag) and whether you need a new version number.

**What to measure.** Failure counts per client/server pair; number of changes classified correctly against the answer key below.

**Expected observations.** Answer key (justify before you look): 1 neither breaks (tolerant client ignores unknown fields; `jq` expression above does not look at it); 2 breaks old clients (new server, old client), forward-compatible for new client reading old server only if it treats the field as optional; 3 breaks strict old clients (new server) and is the classic enum trap, harmless for a tolerant reader; 4 breaks both directions; 5 is a remove plus an add, so it breaks old clients on a new server and new clients on an old server; 6 breaks old clients (they do not send it) and is fine for new clients on an old server only if ignored (unknown request fields are ignored); 7 breaks old clients that sent 101-1000 (a request-side narrowing is breaking); 8 is a silent behavioral change: schema-compatible but breaks clients that assumed 50; 9 is compatible if the old path still works (an additive change); 10 is the worst kind: schema-identical, semantics changed, no tool will catch it; only a contract test with real values does.

**Break it.** Run your v1 client against a response with extra fields in different positions, a field order change, and a `null` where you had a number. Which changes does your "tolerant" parser still reject? Add a contract test (a saved v1 response fixture run through the *server's* current serializer or schema validator) that would have caught change 10, and show it failing against a server that returns cents.

**Reflection questions.**

1. Why is "adding an enum value" breaking in some ecosystems and not others? (Protobuf open enums versus generated closed enums; JSON strings in strict clients.)
2. What belongs in a published compatibility policy (deprecation window, sunset header, versions supported)?
3. How would consumer-driven contract tests change the order of work in task 5?

**Cleanup.** Stop your two servers; `rm -rf /tmp/m11/lab10`.

---

## Lab 11: The overload contract (429 versus 503, Retry-After, load shedding)

**Goal.** Define and measure what an API does when offered more than it can serve: bounded queue, fast rejection with a retry hint, and a well-behaved client that honors it.

**Prerequisites / setup.**

```sh
mkdir -p /tmp/m11/lab11 && cd /tmp/m11/lab11
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0}'
```

Capacity: 8 concurrent / 20 ms = 400 requests/s.

**Tasks.**

1. Capacity step test with a ramp: `sdm load http --url http://localhost:9000/ --rps-profile "0s:50,60s:800" --duration 60s --report json --interval 1s > ramp.json 2> ramp.txt`. Find the first second where `503` appears and the offered rate then; find where p99 of accepted requests peaks. Predict: 503 appears near 400 rps (plus queue absorption), accepted p99 is bounded by about (16 + 8) / 400 s = 60 ms (roughly `(queue_len + max_concurrent) x 20 ms / 8`... compute it: a request that finds the queue full is rejected; one that enters at the back waits for 16 ahead of it served 8 at a time = 2 service rounds, then its own 20 ms: about 60 ms).
2. Constant overload: 1000 rps for 60 s. Record the status mix (expected: about 40% accepted, 60% 503; accepted throughput about 400/s), accepted p50/p99, and rejected latency (503s are fast; find their latency by running a second load at 1 rps with `--report json` and reading its p50, or by inspecting `--interval` output).
3. Client behaviour. Write a client loop in shell that, on 503, sleeps for the value of `Retry-After` (assume the backend does not send it; add 1 s as the default) plus random jitter 0-500 ms and retries up to 3 times; run 4 copies in parallel at roughly 300 rps each (use `sdm load` for open-loop offered load; the shell client is the *polite* subpopulation: 10% of traffic). Compare overall success and the leaf's `served` to the "impolite" baseline with immediate retries (a client that retries at once, 3 times).
4. Rate limiting (per-tenant) at the application layer is outside what `sdm backend` can do; instead specify it for your own service and verify with `sdm load http --header "X-Tenant: acme"` and `--header "X-Tenant: globex"`: a token bucket of 100/s burst 200 per tenant must give `acme` (offered 500/s) about 100/s accepted in steady state with 429 and `Retry-After`, while `globex` (offered 50/s) sees 0 errors. Run the two loads simultaneously for 60 s. Expected: noisy-neighbor isolation (globex p99 unchanged).
5. Load shedding by priority: expose `GET /v1/orders` (high priority) and `GET /v1/export` (low priority) on your own service with a shared worker pool of 8; shed `/export` when queue depth exceeds 8. Drive both at 600 rps total. Expected: `/orders` success stays above 99%, `/export` success drops.

**What to measure.** `status_counts` (200, 429, 503), accepted p50/p99, rejected-latency, accepted throughput, per-tenant success, `served` and `rejected` from `stats 9000`.

**Expected observations (hardware-dependent).** Accepted p99 stays near the queue bound (tens of ms) even at 2.5x overload; this is the point of a bounded queue. Without the bound (set `queue_len` to 100000) accepted p99 grows without limit through the run and most responses miss any client timeout. Polite clients recover goodput within a few seconds after the overload ends; impolite clients keep offered load above capacity longer.

**Break it.** Remove the queue bound (`cfg 9000 '{"queue_len":100000}'`), run the 1000 rps overload for 60 s with `--timeout 1s` on the generator, then stop the load. Poll `stats 9000` for `queue_depth` and time how long the backend keeps working through requests no client is waiting for (goodput zero while the CPU is busy). That is the "wasted work after timeout" failure; record the drain time.

**Reflection questions.**

1. 429 versus 503: which one means "you, specifically, are over quota" and which "the service is overloaded"? What should a client do differently?
2. Why is a queue length of 16 here a *design parameter* and not a tuning detail?
3. Which requests would you shed first in a real marketplace, and who decides?

**Cleanup.** `cleanup_procs`.

---

## Lab 12: Architecture cost model (serverless versus provisioned, cross-AZ chatter)

**Goal.** Build the cost arithmetic from section 12.2 of the lesson, driven by *measured* request size, latency and capacity from your own labs, and find the break-even point.

**Prerequisites / setup.** A spreadsheet or a shell with `awk`. Prices below are **assumptions for the exercise, not quotes**: replace them with current numbers for your provider. Measured inputs come from earlier labs: average request plus response bytes (`curl -w '%{size_download} %{size_upload}'` on your endpoints), the per-hop latency from lab 1, and the peak capacity of one instance (run `sdm load http --url http://localhost:9000/ --rps-profile "0s:100,120s:3000" --duration 120s --report json` against your own service and find the knee where p99 leaves its flat region).

Assumptions: function price 0.20 USD per million invocations plus 0.0000166667 USD per GB-second; function memory 0.5 GB; average duration 100 ms; provisioned instance 0.0416 USD per hour, two instances minimum for availability; 730 hours per month; cross-AZ data transfer 0.01 USD per GB each direction.

**Tasks.**

1. Per-request function cost: 0.2 / 1,000,000 + 0.5 x 0.1 x 0.0000166667 = 0.0000002 + 0.000000833 = about 1.033e-6 USD.
2. Provisioned cost per month: 2 x 0.0416 x 730 = 60.74 USD. Break-even requests per month: 60.74 / 1.0333e-6 = about 58.8 million, which is about 22.4 requests per second averaged over the month. Reproduce these with `awk` and put them in your notes.
3. Capacity check: two instances at your measured per-instance knee `K` (say 600 rps) serve 1200 rps. At what average rps does the function cost equal the instances, and what is the utilization of the instances at that point? (For `K` = 600: 22.4 / 1200 = 1.9% utilization. Provisioned wins once you run it more than about 2% busy on average; serverless wins for spiky, mostly idle workloads.)
4. Burst: traffic of 20x for 30 s every hour. Compute the extra provisioned instances needed to absorb 20x of 200 rps = 4000 rps at your `K`, and their monthly cost if kept always on versus the function bill for the burst.
5. Cross-AZ chatter. A user request makes 4 inter-service hops each carrying 20 KB total (request plus response) across AZs; at 2000 rps for a month (2000 x 2,628,000 s = 5.256 billion requests): bytes = 5.256e9 x 4 x 20,000 = 4.2e14 bytes = 420.5 TB; at 0.01 USD per GB (both directions are billed, so all bytes) = 4,205 USD per month if every hop crosses an AZ. With 3 AZs and random placement 2/3 of hops cross: 2,803 USD. Reproduce, then compute the same for 1 hop (the modular monolith) and 3 hops.
6. Add your own measured numbers and produce one table: architecture (monolith, 3 services), hops per request, bytes per request, cross-AZ cost per month at 200, 2000 and 20,000 rps.

**What to measure.** Per-instance knee `K`; bytes per request; arithmetic outputs.

**Expected observations.** Break-even about 22 rps average (assumed prices); at 2000 rps with 4 cross-AZ hops the transfer line item is the same order of magnitude as the compute line item and grows linearly with hops. The qualitative result: network cost is invisible in a monolith and a first-class line item in a chatty service graph.

**Break it.** Change the assumption that matters most: double the average duration to 200 ms and halve the memory to 0.25 GB (the product is the same for GB-seconds, so cost per request is unchanged), then quadruple duration to 400 ms at 0.5 GB and compute how far break-even moves. Then tell which of your assumptions you would have to be wrong about by 5x before the decision flips.

**Reflection questions.**

1. Which costs scale with requests, which with provisioned capacity, and which with people (on-call, platform)?
2. When is "cheaper per request" the wrong objective?
3. What measurement would you add to the observability stack to catch a cross-AZ bill surprise early?

**Cleanup.** None.

---

## Tool requests

Wanted capabilities that `tools/CONTRACT.md` does not provide today. Labs above work around them as stated; do not invent flags.

1. `sdm proxy`: per-direction faults (for example `drop_response_only` or `after_bytes_close_direction=downstream`) so lab 9 can drop *only the response* after the request is delivered. Today `drop_rate` closes mid-stream in either direction and the lab relies on the application-level crash hook for the exact "effect committed, response lost" case.
2. `sdm backend`: configurable response body and headers (for example `retry_after_ms` on shed responses and a canned JSON body per path) so labs 10 and 11 need no hand-written server for the "server" side of compatibility and overload demos.
3. `sdm backend`: an option to emit `Retry-After` on 503 responses, and a `GET /__admin/stats` field counting requests per path, to make lab 7 split counting exact without per-path scripts.
4. `sdm load http`: a `--per-path-report` (status and latency per path from `--path-file`), which lab 7 would use to verify routing by path and lab 11 to separate priority classes.
5. `sdm load http`: a `--header-file` or per-request header variation (for example a rotating `Idempotency-Key` from a file) for labs 9 and 11 so each request carries a distinct key without shell loops.
6. `sdm gen trace --kind catalog`: documentation of the exact path shapes it emits, so the project's read-heavy traces can be generated rather than built with `awk`.
