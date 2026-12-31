# Module 07 project: build an L7 load balancer and prove it with failure injection

Build (in any language) an L7 HTTP load balancer that meets the written specification below: pluggable selection algorithms,
active and passive health checks with slow start, graceful drain, per-client rate limiting, load shedding, and a metrics endpoint.
Then prove its behavior with a scripted failure-injection test suite driven by `sdm`, measure its capacity, and deliver a design
document with capacity numbers. Plan for 6-8 sessions of 2-3 hours (the milestone table has the order).

The project is **language-agnostic**: the learner chooses language, framework and libraries. The only contract is the observable
behavior: HTTP, JSON, files, signals and Prometheus text metrics. All test scripts below treat your balancer as a black box started by
`./run.sh CONFIG.json` (a wrapper script of your choice that runs it in the foreground and exits on `SIGTERM`).

Prerequisites: the lesson (`README.md`) sections 4, 6, 10, 11, 14 and labs 1-4 and 6-7. Tools: `sdm` (`tools/CONTRACT.md`), `curl`,
`jq`, `awk`. The tests run entirely on the host (backends are `sdm backend` processes), so Docker is not required; Docker is
optional for the observability stretch goal (`infra/compose/observability.yml`).

## 1. Scenario

You are the platform engineer for a product whose API runs on four to sixteen identical stateless instances. The company currently
uses a hardware balancer with round robin and a 30-second health check, and has three recurring problems:

1. One slow instance (garbage collection, noisy neighbor) drags down the p99 of the whole service for minutes.
2. Every deploy produces 5-10 seconds of 502s because instances are killed before the balancer stops sending them traffic.
3. A single partner's batch job (up to 400 requests per second against a contract of 50) periodically starves other customers.

Management will not buy another appliance. You will build a small software L7 balancer, in front of an HTTP API, that fixes all
three, behaves predictably when the fleet is partially down or overloaded, and exposes enough metrics for on-call to diagnose it. Before
production, it must be shown to survive a scripted set of failures, with numbers in a design document.

## 2. Requirements

Each requirement is numbered and testable; the test that verifies it (section 5) is in brackets. "Backend" means an upstream HTTP server;
tests use `sdm backend`. All durations in configuration are strings such as `500ms`, `5s`, `1m`.

### 2.1 Proxying

* **R1** Listens on `listen` (default `127.0.0.1:8100`), proxies HTTP/1.1 requests of any method to a selected backend, returning the
  backend's status, headers and body unmodified except as listed in R2. [T01]
* **R2** Appends the client address to `X-Forwarded-For`, removes hop-by-hop headers (`Connection`, `Keep-Alive`, `Transfer-Encoding` as
  applicable, `Upgrade` unless WebSocket is a stretch goal), and passes `Host` through. [T01]
* **R3** Supports client keep-alive and upstream connection reuse (a pool of idle upstream connections per backend). With
  `--keepalive on` in `sdm load` at 1,000 rps, the number of established TCP connections from the balancer to each backend stays below 100
  (`lsof -nP -iTCP:9201 -sTCP:ESTABLISHED | wc -l`, minus the listener) instead of growing with the request count. [T01]
* **R4** Errors: `502` when the selected backend fails to connect or resets before a response and retries are exhausted; `504` when the
  upstream timeout elapses; `503` with `Retry-After` when no backend is eligible or the request is shed (R19); `429` when rate limited (R16). [T05, T08, T09]
* **R5** Timeouts are configurable and enforced: `timeouts.connect` (default 200ms), `timeouts.upstream` (total time to response headers, default 2s),
  `timeouts.idle` (idle client connection, default 30s). [T05]

### 2.2 Selection

* **R6** Algorithms selectable by `algorithm` in the configuration and switchable at runtime with `PUT /admin/algorithm` (JSON body
  `{"algorithm":"leastconn"}`) without dropping in-flight requests or connections: `rr` (round robin), `wrr` (smooth weighted round robin, using
  `weight`), `leastconn` (fewest in-flight requests, weight-aware: minimize in_flight/weight), `p2c` (two random eligible backends, pick the one with the
  smaller in_flight/weight; two distinct backends when at least two are eligible), `chash` (consistent hashing on a request key, with bounded load). [T02, T03]
* **R7** `chash` key is `chash.key` (`header:NAME`, `path`, or `ip`); with `chash.bound` = c (default 1.25) a backend never exceeds
  c x (average in-flight + 1) in-flight requests; excess spills to the next backend on the ring. Removing one of n backends from the eligible set
  moves at most `1/n + 5%` of keys (measured over at least 1,000 distinct keys); keys on surviving backends do not move. [T03]
* **R8** Only backends in state `healthy`, or `warming` at reduced weight (R12), are eligible. If **no** backend is eligible but some exist in state
  `down` or `ejected`, apply the panic rule: when fewer than `health.panic_threshold` (default 0.5) of the configured backends are eligible, route
  across **all non-draining** backends regardless of state (the balancer must never let ejections reduce capacity below demand), and increment
  `lb_panic_routes_total`. [T04]

### 2.3 Health, ejection, warm-up

* **R9** Active health check: every `health.interval` (default `500ms`) send `GET health.path` (default `/health`) with timeout `health.timeout`
  (default `300ms`) to every backend; success is 2xx. `health.fall` (default 3) consecutive failures mark a backend `down`; `health.rise`
  (default 2) consecutive successes mark it up again. Probes run independently of client traffic. [T04]
* **R10** Passive ejection: after `passive.consecutive_failures` (default 3) consecutive failed real requests (connect error, reset, timeout, or 5xx)
  to a backend, mark it `ejected` for `passive.eject_for` (default `5s`), doubling on each repeat ejection (cap `60s`), never ejecting more than
  `passive.max_eject_percent` (default 50) of backends. An ejected backend is re-admitted when the ejection expires **and** the next active probe succeeds. [T05]
* **R11** The state machine is exactly: `warming -> healthy -> (suspect) -> down|ejected -> warming`, plus `draining -> drained` (R13). A backend starts in `warming`
  at balancer start. [T04]
* **R12** Slow start: after entering `warming` (start-up, recovery from `down` or `ejected`, `undrain`), the backend's effective weight ramps linearly from
  10% to 100% of `weight` over `health.slow_start` (default `10s`), and it becomes `healthy` when the ramp completes. `GET /admin/backends` reports
  `effective_weight`. [T04]

### 2.4 Graceful drain and shutdown

* **R13** `POST /admin/backends/{id}/drain` stops new requests to the backend immediately (no request that *starts* after the call returns goes to it), lets
  in-flight requests finish, and moves it to `drained` when its in-flight count reaches 0 or after `drain.deadline` (default `30s`) when remaining requests are
  aborted and counted in `lb_drain_aborted_total`. `POST /admin/backends/{id}/undrain` returns it to `warming`. Draining must produce **zero** failed requests when
  all in-flight requests complete within the deadline. [T06]
* **R14** On `SIGTERM` the balancer stops accepting new connections, finishes in-flight requests (up to 10 s), sends `Connection: close` on responses to keep-alive
  clients after the signal, then exits 0. [T11]
* **R15** `GET /admin/backends` returns a JSON array of `{id, addr, state, weight, effective_weight, in_flight}`; `GET /admin/config` returns the active
  configuration. [T04, T06]

### 2.5 Rate limiting and shedding

* **R16** Per-client token bucket: key from `rate_limit.key` (`header:NAME`), falling back to the client IP if the header is absent; `rate_limit.rate` tokens per
  second and `rate_limit.burst` capacity. Rejection: `429` with `Retry-After` (integer seconds, at least 1) and `X-Retry-After-Ms` (exact). Admitted responses carry
  `X-RateLimit-Remaining`. Invariant: a client is never admitted more than burst + rate x T requests in any interval T. [T07]
* **R17** Fairness: a client over its limit does not change latency or error rate for a client within its limit by more than 10% (p99). [T07]
* **R18** Bounded memory: at most `rate_limit.max_keys` tracked clients (default 200,000) with idle eviction after `rate_limit.idle_ttl` (default `60s`). When
  full, evict the least recently used. [T07]
* **R19** Load shedding: when total in-flight proxied requests reach `shed.max_in_flight`, further requests are rejected immediately with `503` and
  `Retry-After: 1`, before selecting a backend. Rejection must cost far less than service (p99 of rejected requests under 20 ms at 3x overload). [T08]
* **R20** Retries: a request may be retried **once**, on a different backend, only if (a) the method is `GET`, `HEAD` or `OPTIONS`, and (b) the failure is a connection failure,
  a connection reset before any response byte, or a `503` from the backend. A retry budget applies: retries in a rolling 10-second window may not exceed
  `retry.budget_ratio` (default 0.1) of requests received in that window, plus 10 per second as a floor. Rate-limited and shed requests are never retried. [T05, T09]

### 2.6 Observability

* **R21** `GET /metrics` on the admin address in Prometheus text exposition format, with at least these metrics (names exact; labels shown):
  `lb_requests_total{code_class}` (counter; `2xx`, `3xx`, `4xx`, `5xx`), `lb_backend_requests_total{backend}`, `lb_backend_up{backend}` (gauge 1 or 0),
  `lb_backend_in_flight{backend}`, `lb_request_duration_seconds` (histogram with buckets 0.001 ... 5), `lb_rate_limited_total`, `lb_shed_total`,
  `lb_retries_total`, `lb_retry_budget_denied_total`, `lb_health_checks_total{backend,result}`, `lb_ejections_total{backend}`, `lb_panic_routes_total`,
  `lb_drain_aborted_total`, `lb_config_algorithm{algorithm}` (gauge 1 for the active one). [T10]
* **R22** One log line per request on stdout or a file: timestamp, client, method, path, backend, status, total duration, upstream duration, attempts. (Not
  machine-tested; reviewed in the design document.)

### 2.7 Non-functional

* **R23** Overhead: with a healthy fleet, the balancer adds at most 1 ms to p50 and 5 ms to p99 versus direct-to-backend at 50% of its measured single-core maximum. [T01]
* **R24** The balancer never crashes or leaks descriptors on any injected failure in the suite: after the full suite, open descriptors (`ls /proc/PID/fd | wc -l` on
  Linux, `lsof -p PID | wc -l` on macOS) are within 20% of the idle value. [T12]

## 3. Load profile

Backends: four `sdm backend` processes on ports 9201-9204 unless a test says otherwise.

```sh
for i in 1 2 3 4; do sdm backend --port 920$i --name b$i & done
# baseline fleet: 20 ms constant service time, 8 concurrent slots (capacity 400 rps each, 1,600 total), bounded queue
for p in 9201 9202 9203 9204; do
  curl -s -X POST localhost:$p/__admin/config -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'
done
```

| Profile | Command | Purpose |
|---|---|---|
| Steady | `sdm load http --url http://127.0.0.1:8100/ --rps 1000 --duration 60s --warmup 5s --timeout 2s --report json --out steady.json` | baseline latency, share, overhead |
| Ramp | `sdm load http --url http://127.0.0.1:8100/ --rps-profile "0s:100,60s:1600,120s:100" --duration 120s --timeout 2s --report json --out ramp.json` | find the knee |
| Overload | `sdm load http --url http://127.0.0.1:8100/ --rps 4000 --duration 30s --timeout 1s --concurrency 2048 --report json --out overload.json` | 2.5x capacity, shedding |
| Heavy client | `sdm load http --url http://127.0.0.1:8100/ --header "X-Client-Id: heavy" --rps 400 --duration 30s` | rate limit test (contract 50 rps) |
| Polite client | `sdm load http --url http://127.0.0.1:8100/ --header "X-Client-Id: polite" --rps 20 --duration 30s` | fairness check |
| Slow requests | path file with `/work?ms=200`, 400 rps | drain and shutdown |
| Many clients | `sdm gen users --count 1m --seed 7` ids as `?client=` (or header via your own driver) | table size and eviction |

Full-scale runs (design document appendix): 5 minutes at each of 500, 1,000 and 1,500 rps with 3 seeds of fault injection timing, and the many-clients run with
20M distinct client ids (`--count 20m`, streamed; expect a few GB of path file, so generate on the fly with `--out -`).

## 4. SLOs

SLOs apply with all four backends healthy unless stated; values are **targets to hit on a developer laptop**; where your hardware cannot, record the measured number and
justify the gap in the design document.

| # | SLI | Objective |
|---|---|---|
| S1 | Steady 1,000 rps, 60 s, 20 ms backends: error ratio and p99 | 0 errors; p99 <= 30 ms (20 ms service + queueing at 62% utilization + hop; record yours) |
| S2 | Heterogeneous fleet (b1 at 100 ms): `p2c` or `leastconn` at 900 rps, 30 s | error ratio <= 1%; `rr` on the same fleet must show >= 10% errors (proves the test is sensitive) |
| S3 | Crash (`fail_mode: reset`) of one backend at 1,000 rps, 40 s | failed requests <= 20; backend marked `ejected` or `down` within 1 s of the first failure |
| S4 | Graceful drain of one backend at 400 rps of 200 ms requests | exactly 0 failed requests; backend reaches `drained` within `drain.deadline` |
| S5 | Heavy client at 8x its limit for 20 s | admitted within +-5% of burst + rate x 20 s; polite client: 0 rejections and p99 within +10% of its solo p99 |
| S6 | 4,000 rps for 30 s with `shed.max_in_flight` = 32 | goodput >= 1,300 rps; shed responses p99 <= 20 ms; no crash; memory growth < 10% |
| S7 | Retry budget under mass 503s | retries / requests <= 0.11 over the run |
| S8 | Recovery: after a backend recovers, time to `healthy` | `rise` x interval + slow_start (+-1 s) |
| S9 | Balancer SIGTERM under 400 rps of 300 ms requests | 0 resets, 0 5xx; exit code 0 within 10 s |
| S10 | Capacity (your measured number, no target) | max sustainable rps per core with p99 within S1's budget; report it |

## 5. Acceptance tests

Put these under `tests/` in your solution. They are black-box shell scripts: they start `sdm backend` processes, start your balancer via
`./run.sh`, drive `sdm load http`, inject faults through the backends' admin API (or `sdm proxy`), and assert on reports and on the
balancer's own endpoints. Each exits non-zero on failure. The helpers are in `tests/lib.sh`; thresholds mirror section 4.

```sh
#!/usr/bin/env bash
# tests/lib.sh
set -u
SDM=${SDM:-sdm}; LB=http://127.0.0.1:8100; ADM=http://127.0.0.1:8101
W=${W:-/tmp/sdm-m07-proj}; mkdir -p "$W"
BP="9201 9202 9203 9204"
FLEET='{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'

bcfg()  { curl -fsS -X POST "127.0.0.1:$1/__admin/config" -d "$2" >/dev/null; }
start_backends() {
  i=0; for p in $BP; do i=$((i+1)); "$SDM" backend --port "$p" --name "b$i" >"$W/b$i.log" 2>&1 & echo $! >"$W/b$i.pid"; done
  for p in $BP; do "$SDM" util wait-http "http://127.0.0.1:$p/health" --timeout 20s || exit 2; bcfg "$p" "$FLEET"; done; }
stop_backends() { for f in "$W"/b*.pid; do [ -f "$f" ] && kill "$(cat "$f")" 2>/dev/null; rm -f "$f"; done; }
start_lb() { ./run.sh "$1" >"$W/lb.log" 2>&1 & echo $! >"$W/lb.pid"; "$SDM" util wait-http "$ADM/metrics" --timeout 20s || exit 2; }
stop_lb()  { [ -f "$W/lb.pid" ] && { kill -TERM "$(cat "$W/lb.pid")" 2>/dev/null; wait "$(cat "$W/lb.pid")" 2>/dev/null; rm -f "$W/lb.pid"; }; }
cleanup()  { stop_lb; stop_backends; }
trap cleanup EXIT

# load NAME sdm-load-args...   -> $W/NAME.json
load()  { n=$1; shift; "$SDM" load http "$@" --report json --out "$W/$n.json" >/dev/null; }
fld()   { jq -s -r "last | $2" "$W/$1.json"; }                  # fld NAME '.ok_2xx'
sent()  { fld "$1" '.sent'; }
okc()   { fld "$1" '.ok_2xx'; }
errs()  { awk -v s="$(sent "$1")" -v o="$(okc "$1")" 'BEGIN{printf "%.5f", (s-o)/s}'; }
code()  { fld "$1" ".status_counts[\"$2\"] // 0"; }
metric(){ curl -fsS "$ADM/metrics" | awk -v m="$1" '$1==m{print $2; exit}'; }
state() { curl -fsS "$ADM/admin/backends" | jq -r ".[] | select(.id==\"$1\") | .state"; }
served(){ curl -fsS "127.0.0.1:$1/__admin/stats" | jq -r '.served'; }
now()   { perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }

PASS=0; FAILN=0
check() {   # check NAME EXPR_AS_AWK_TRUE_IF_OK ; e.g. check "errors<=1%" "$e <= 0.01"
  if awk "BEGIN{exit !($2)}"; then echo "PASS $1"; PASS=$((PASS+1)); else echo "FAIL $1 ($2)"; FAILN=$((FAILN+1)); fi; }
finish() { echo "passed=$PASS failed=$FAILN"; [ "$FAILN" -eq 0 ]; }
```

A complete, runnable set of three tests as a template (write the other nine in the same style):

```sh
#!/usr/bin/env bash
# tests/t01_baseline.sh  (R1-R3, R23, S1)
. "$(dirname "$0")/lib.sh"
start_backends; start_lb tests/rr.json                      # tests/rr.json: algorithm "rr", 4 backends 9201..9204
B=$(for p in $BP; do served $p; done | paste -sd' ' -)
load t01 --url $LB/ --rps 1000 --duration 60s --warmup 5s --timeout 2s
A=$(for p in $BP; do served $p; done | paste -sd' ' -)
e=$(errs t01); p99=$(fld t01 '.latency_ms.p99')
check "S1 zero errors" "$e == 0"
check "S1 p99 <= 30 ms (record your number)" "$p99 <= 30"
set -- $A; a1=$1; a2=$2; a3=$3; a4=$4; set -- $B
tot=$(( (a1-$1)+(a2-$2)+(a3-$3)+(a4-$4) )); mx=$(( a1-$1 )); [ $(( a2-$2 )) -gt $mx ] && mx=$(( a2-$2 ))
check "rr share within 2% of 25%" "$mx / $tot <= 0.27"
curl -fsS -H 'X-Forwarded-For: 203.0.113.9' -D - -o /dev/null $LB/ | grep -qi '^x-backend:' && check "X-Backend passthrough" "1" || check "X-Backend passthrough" "0"
finish
```

```sh
#!/usr/bin/env bash
# tests/t06_drain.sh  (R13, R15, S4)
. "$(dirname "$0")/lib.sh"
start_backends; start_lb tests/p2c.json
for p in $BP; do bcfg $p '{"latency_ms":{"dist":"const","mean":200},"max_concurrent":100,"queue_len":100}'; done
printf '/work?ms=200\n' > "$W/work.paths"
load t06 --url $LB --path-file "$W/work.paths" --rps 400 --duration 40s --warmup 5s --timeout 3s &   # background
LP=$!; sleep 18
curl -fsS -X POST $ADM/admin/backends/b4/drain >/dev/null; T0=$(now)
until [ "$(state b4)" = drained ]; do sleep 0.1; [ "$(echo "$(now) - $T0 > 31" | bc)" = 1 ] && break; done
t_drain=$(echo "$(now) - $T0" | bc)
S1=$(served 9204); sleep 3; S2=$(served 9204)
wait $LP
check "S4 zero failed requests" "$(errs t06) == 0"
check "b4 reached drained" "$([ "$(state b4)" = drained ] && echo 1 || echo 0) == 1"
check "drain completed in <= 5 s for 200 ms requests" "$t_drain <= 5"
check "no new requests after drained" "$S2 == $S1"
finish
```

```sh
#!/usr/bin/env bash
# tests/t07_ratelimit.sh  (R16-R18, S5) ; config tests/rl.json: algorithm p2c, rate_limit.rate 50, burst 100, key header:X-Client-Id
. "$(dirname "$0")/lib.sh"
start_backends; start_lb tests/rl.json
load t07_polite_solo --url $LB/ --header "X-Client-Id: polite" --rps 20 --duration 10s --timeout 2s
load t07_heavy  --url $LB/ --header "X-Client-Id: heavy"  --rps 400 --duration 20s --timeout 2s &
LP=$!
load t07_polite --url $LB/ --header "X-Client-Id: polite" --rps 20  --duration 20s --timeout 2s
wait $LP
adm=$(okc t07_heavy)                       # expect 100 + 50*20 = 1100
check "heavy admitted within 5% of burst+rate*T" "$adm >= 1045 && $adm <= 1155"
check "polite never limited" "$(code t07_polite 429) == 0"
check "polite p99 within +10% (or +2 ms) of solo" "$(fld t07_polite '.latency_ms.p99') <= $(fld t07_polite_solo '.latency_ms.p99') * 1.10 + 2"
# exhaust a fresh client, then honor X-Retry-After-Ms exactly
for i in $(seq 150); do curl -s -o /dev/null -H 'X-Client-Id: probe' $LB/; done
ra=$(curl -s -D - -o /dev/null -H 'X-Client-Id: probe' $LB/ | awk -F': ' 'tolower($1)=="x-retry-after-ms"{gsub("\r","",$2); print $2}')
check "Retry-After-Ms present" "${ra:-0} > 0"
perl -MTime::HiRes=sleep -e "sleep(${ra:-0}/1000 + 0.005)"
check "request after waiting succeeds" "$(curl -s -o /dev/null -w '%{http_code}' -H 'X-Client-Id: probe' $LB/) == 200"
finish
```

The nine other tests (write them following the same pattern; the table gives configuration, injection, assertion):

| Test | Covers | Configuration | Injection | Assertion |
|---|---|---|---|---|
| T02 `t02_heterogeneous.sh` | R6, S2 | b1 at 100 ms (`max_concurrent 8`), others 20 ms | for `rr`, `p2c`, `leastconn` (via `PUT /admin/algorithm`): 900 rps, 30 s | `rr` error ratio >= 0.10; `p2c`, `leastconn` <= 0.01 |
| T03 `t03_chash.sh` | R7 | `chash` on `header:X-Client-Id` | 1,000 distinct ids, one `curl` each reading `X-Backend` (record map); drain b3; re-read; repeat the same request 50x for 20 ids | each id maps to one backend (50/50); after removing b3, ids not previously on b3 unchanged (100%); total moved <= 1/4 + 5% |
| T04 `t04_health.sh` | R8, R9, R11, R12, S8 | `interval 500ms, timeout 300ms, fall 3, rise 2, slow_start 10s` | `bcfg 9202 '{"healthy":false}'`, poll `state b2`; restore; poll `effective_weight` each 500 ms; then fail **all four** | `down` within `fall x interval + timeout + 500 ms` = 2.3 s; recovery to `healthy` in `rise x interval + 10 s` +-1 s; `effective_weight` is non-decreasing and starts <= 0.2 x weight; with all four failed, requests are still routed and `lb_panic_routes_total` > 0 |
| T05 `t05_crash.sh` | R4, R5, R10, S3 | passive defaults, retry on | 1,000 rps, 40 s; at t = 15 s `bcfg 9203 '{"fail_mode":"reset"}'`; later `'{"fail_mode":"hang"}'` on b2 with `timeouts.upstream 500ms` | failed <= 20 for reset; hang case: `504` count > 0 and b2 `ejected`; `lb_ejections_total{backend="b3"}` >= 1 |
| T08 `t08_shed.sh` | R19, S6 | `shed.max_in_flight 32` | overload profile (4,000 rps, 30 s) | goodput `ok_2xx/30` >= 1,300; `lb_shed_total` > 0; sampled RSS before/after within 10% |
| T09 `t09_retrybudget.sh` | R20, S7 | all backends `max_concurrent 1`, `queue_len 0`, 50 ms | 800 rps, 30 s | `lb_retries_total / lb_requests_total` <= 0.11; `lb_retry_budget_denied_total` > 0 |
| T10 `t10_metrics.sh` | R21 | any | one scrape after load | every metric name of R21 is present (`grep -c`); `lb_requests_total` sums to `sent` within 0.1% |
| T11 `t11_sigterm.sh` | R14, S9 | `p2c` | 400 rps of `/work?ms=300`, `SIGTERM` at 10 s | `errors.reset` = 0 and no 5xx; the process exits 0 within 10 s; **connect errors after the signal are expected** (not counted) |
| T12 `t12_soak.sh` | R24 | all | run T05, T06, T08 back to back against one balancer process; many-clients run with 1M ids | descriptors and RSS stable (<= +20%); `lb.log` free of panics/tracebacks |

`tests/run_all.sh` runs every test, prints a pass/fail table, and exits non-zero if any test failed. Results must be recorded in the design document
(appendix A) with seeds, durations and the commit of your balancer.

Tests are **deterministic where possible** (fixed `--seed` for `sdm gen`; fixed rates and durations) but fault injection timing and error injection are
real-time, so assert on ranges. Re-run any flaky assertion 5 times before changing a threshold, and document the changed threshold.

## 6. Milestones

| # | Session | Deliverable | Done when |
|---|---|---|---|
| M1 | 1 | Proxy core: listen, forward, keep-alive, timeouts, `rr`, admin listener with `/metrics` skeleton, per-request log | T01 passes; p50 overhead (R23) measured and recorded |
| M2 | 2 | All five algorithms, runtime switch, `chash` with bounded load | T02 and T03 pass; unit cross-check of p2c vs your Lab 5 simulator within 15% on mean in-flight |
| M3 | 3 | Active health, state machine, slow start, panic rule, `/admin/backends` | T04 passes; state transitions logged; slow-start ramp plotted from `effective_weight` samples |
| M4 | 4 | Passive ejection, retry with budget, 502/503/504 semantics, drain, SIGTERM | T05, T06, T09, T11 pass |
| M5 | 5 | Rate limiter, shedding, full metric set | T07, T08, T10 pass |
| M6 | 6 | Failure-injection suite complete; capacity measurements; soak | T12 and `run_all.sh` pass 3 times in a row; S10 number recorded |
| M7 | 7-8 | Design document and review | all sections filled; every number has a command and a seed; self-review with the rubric (section 9) >= 80/100 |

## 7. Stretch goals

* **G1 Shadow mode** for the rate limiter (`rate_limit.shadow: true`: count and log, never reject); show with a test that limited counters rise while all requests pass.
* **G2 Peak EWMA**: load score `in_flight x ewma_latency` as an additional algorithm; compare p99 against `p2c` when one backend is slow but not queueing (latency injected
  with `latency_ms` and an unbounded `max_concurrent`). Show the case where it wins and the case where fast-failing backends fool it.
* **G3 Hedging** (idempotent GET only): after the measured p95, send a duplicate to a different backend, count it against the retry budget, and disable it above
  `shed.max_in_flight` x 0.8; show the 99.9th percentile improvement with one slow backend and the +5% load cost.
* **G4 Config reload on `SIGHUP`** with zero dropped requests (add, remove, reweight backends).
* **G5 Canary routing**: weights per pool (`stable` 95, `canary` 5) and the gate from Lab 8 reading your own `/metrics`.
* **G6 Prometheus + Grafana**: `infra/compose/observability.yml` scraping `/metrics`; a dashboard with per-backend rate, in-flight, state, and error ratio.
* **G7 Adaptive concurrency limit** replacing the static `shed.max_in_flight` (AIMD on latency); find the load at which the static limit is wrong by 2x (change backend latency).
* **G8 Two balancer instances**: run two, show `leastconn` herding when counts are local and p2c not (relate to Lab 5), and a shared-nothing rate limit
  that doubles the contract (Lab 6); implement a sync (gossip or Redis from `infra/compose/redis.yml`) and measure its overhead.
* **G9 WebSocket proxying** with a drain that closes connections gradually with jitter.

## 8. Deliverables

Repository layout (suggested):

```
my-lb/
  run.sh                 # ./run.sh CONFIG.json  (foreground; SIGTERM exits)
  src/ ...               # any language
  tests/lib.sh, t01..t12*.sh, run_all.sh, rr.json, p2c.json, rl.json
  results/               # JSON reports and run_all output (commit the summary, not the multi-MB raw files)
  design.md              # section 8.1
  README.md              # how to build, run, configure; table of requirements -> tests
```

### 8.1 Design document (`design.md`)

Copy `templates/design-doc.md` and fill **every** section; headings must be kept. What each section must contain for this project:

| Section | Must contain |
|---|---|
| 1 Summary | what you built, the three headline numbers (max rps/core, error window for a crash, drain error count) |
| 2 Requirements | R1-R24 restated with your interpretation of anything ambiguous; the SLOs S1-S10 you measured against; non-goals (TLS, HTTP/2, config discovery) |
| 3 Estimation | capacity model: required balancer instances for 20,000 rps peak at your measured per-core rps and N+1 plus a headroom factor; probe load (instances x backends / interval); connection count (clients x keep-alive) and memory per rate-limit key x 200,000 keys; bandwidth for 10 KB responses at 20,000 rps (200 MB/s = 1.6 Gbit/s) |
| 4 API | the data-plane behavior (headers added, status mapping R4, rate-limit headers) and the admin API with curl examples; which calls are idempotent |
| 5 Data model | not a database: the in-memory structures (backend table, state machine, ring, bucket map, retry window) with sizes and the concurrency strategy (locks, atomics, sharding); config schema |
| 6 Architecture | component diagram, request flow sequence diagram (admit, route, select, forward, retry), the three control loops (request, health, config); threading/async model |
| 7 Trade-offs considered | at least three decisions with measured data: e.g. p2c versus leastconn as default (your S2 numbers), active versus passive detection (S3 numbers), fixed versus token bucket for the limiter, retry vs no retry for the error window |
| 8 Failure analysis | table covering: backend crash (reset), backend hang, slow backend, all backends down, balancer SIGTERM, flapping backend, 2x/10x overload, one heavy client, config error; each with detection metric, blast radius, tested yes/no (test id) |
| 9 Capacity plan | per-core rps (method: `sdm load` ramp, CPU sampled with `ps -o %cpu=`; rps/core = achieved_rps / (cpu% / 100)), memory per connection and per key, knee of the latency curve, the N+1 sizing from section 3, and where the first bottleneck is (CPU, descriptors, backend capacity) |
| 10 Rollout | how you would introduce it beside the existing balancer: shadow, 1% weighted DNS or upstream split, 25%, 100%; abort metrics; rollback |
| 11 Open questions | at least three honest unknowns (for example TLS cost, multi-instance rate limiting, HTTP/2) with how you would resolve each |
| Appendix | experiments table (command, seed, result) for every number; test output of `run_all.sh`; flame graph or profile summary (stretch) |

The **error window per failure type** table is mandatory in section 9 (or 8), filled from measurements:

| Failure | Detection mechanism | Measured failed requests at 1,000 rps | Measured time to steady state | Prediction from the lesson |
|---|---|---|---|---|
| backend reset-crash | passive + retry | | | about 0 (R20) |
| backend reset-crash, retry disabled | active only | | | 250 rps x (fall x interval) |
| backend hang | timeout + passive | | | requests in flight x upstream timeout |
| backend slow (100 ms vs 20 ms) | p2c/leastconn | | | none, share falls to about 6% |
| drain | readiness + drain | | | 0 |
| balancer SIGTERM | graceful shutdown | | | 0 |

## 9. Grading rubric

Score each criterion 0-4 (0 absent, 1 attempted but broken, 2 works in the simple case, 3 meets the requirement with evidence, 4 exceeds with insight). Weighted total out of 100.
Self-score honestly; a reviewer should be able to reproduce every number.

| Criterion (weight) | 1: Broken | 2: Basic | 3: Meets | 4: Exceeds |
|---|---|---|---|---|
| Algorithms (12) | fewer than 3 work; share not verified | 5 implemented, spot-checked | T02 and T03 pass; shares match theory (6% slow share) | also reproduces Lab 5 numbers inside the balancer; explains herding with a measurement (G8) |
| Health and ejection (14) | state machine ad hoc | active checks only; timings roughly right | T04 and T05 pass; panic rule works; slow start verified numerically | flapping scenario tested with hysteresis; false-positive threshold measured (Lab 3 Part B) |
| Drain and shutdown (12) | restarts drop requests | drain works for short requests | T06, T11 pass with 0 errors; deadline abort counted | drain of long-lived connections handled (G9) or K8s-style preStop procedure documented and tested |
| Rate limiting and shedding (14) | global counter only | per-client works; no memory bound | T07, T08 pass; bounded memory; 429 vs 503 distinguished; Retry-After exact | shadow mode (G1); adaptive limit (G7); fail-open/closed policy discussed with numbers |
| Retries and budget (8) | unbounded retries | single retry, no budget | T09 passes: amplification bounded at 1.1x; only safe methods | storm reproduced (Lab 7) against the balancer in front of a retrying client and bounded |
| Metrics and observability (8) | partial metrics | all names present | T10 passes; metrics consistent with test counts; logs per request | dashboard (G6) and a runbook (`templates/runbook.md`) with alert thresholds |
| Test suite quality (10) | manual testing | some scripts, flaky | all 12 tests deterministic enough to pass 3 times in a row; thresholds justified | suite runs in CI; mutation check: breaking the code (disable draining, disable budget) makes the corresponding test fail |
| Capacity numbers (10) | none | one rps number without CPU context | per-core rps with method, knee of the curve, error window table filled | model predicts the measured knee within 15%; sensitivity analysis |
| Design document (12) | headings only | all sections, few numbers | every number with a command and seed; trade-offs with data; failure table complete | open questions resolved by experiments; document read as an operations handover |

Interpretation: 90+ senior-ready; 75-89 solid, a few gaps in evidence; 60-74 works but unproven; below 60 revisit the failure-injection suite before moving to module 08.
