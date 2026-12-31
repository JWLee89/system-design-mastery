# Module 07 labs: Load balancing and traffic management

Nine hands-on labs. They follow the lesson in `README.md` (section numbers are referenced as "L-x.y"). All labs are
**language-agnostic**: whenever you must write a program, its behaviour is specified through HTTP, CLI output and
acceptance checks, and you may use any language. Tools: `sdm` (see `tools/CONTRACT.md`), the Docker Compose stacks
`infra/compose/haproxy.yml` and `infra/compose/nginx.yml` (and optionally `redis.yml`, `observability.yml`), `curl`,
`jq`, `awk`, `perl` (only for a millisecond clock).

Every number under "Expected observations" is a range or a shape, not a promise. Anything that depends on your CPU,
Docker Desktop's network layer or the HAProxy/nginx build is labeled **(hardware-dependent)**. Numbers derived from
theory (Erlang C, binomial tests, detection windows) are exact up to sampling noise. Where a lab says "predict first",
write your prediction down before you run the experiment: the learning is in the gap.

| Lab | Topic | Stacks | You write code? | Time |
|---|---|---|---|---|
| 1 | Baseline: four backends behind HAProxy and nginx, reading stats | `haproxy.yml`, `nginx.yml` | no | 1.5 h |
| 2 | Algorithms under heterogeneous backends; overload | `haproxy.yml` | no | 2.5 h |
| 3 | Health-check tuning: detection time, false positives, slow start | `haproxy.yml` | no | 2 h |
| 4 | Kill a backend under load; measure the error window | `haproxy.yml`, `nginx.yml` | no | 2 h |
| 5 | Power of two choices in a simulator you write, checked against `sdm sim queue` | none | yes (simulator) | 2.5 h |
| 6 | Rate limiters: token bucket and sliding window, burst behavior | none (`redis.yml` optional) | yes (limiter service) | 3 h |
| 7 | Retry storm reproduction and the retry budget | none | yes (retrying proxy) | 3 h |
| 8 | Canary rollout with weights, including a bad canary | `haproxy.yml` | a small gate script | 2.5 h |
| 9 | Connection draining: zero-error deploy versus naive restart | `haproxy.yml` | no | 1.5 h |

## 0. Common setup

Run everything from the repository root. Build the toolbox once:

```sh
( cd tools && cargo build --release )
export PATH="$PWD/tools/target/release:$PATH"
sdm load http --help | head -5          # sanity check; must print usage, exit 0
export W=/tmp/sdm-m07 && mkdir -p "$W"   # scratch directory for traces, reports, notes
```

Shell helpers used by several labs (paste into your shell, or save as `$W/env.sh` and `source` it):

```sh
HP="9101 9102 9103 9104"     # admin ports of the haproxy.yml backends (LB on 8080, stats on 8404)
NP="9111 9112 9113 9114"     # admin ports of the nginx.yml backends (LB on 8081)

now()   { perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }          # epoch seconds, ms resolution
bcfg()  { p=$1; shift; curl -fsS -X POST "localhost:$p/__admin/config" -d "$1" >/dev/null; }
reset_backends() {   # usage: reset_backends "$HP"   (baseline: 5 ms constant service time, no faults)
  for p in $1; do bcfg "$p" '{"latency_ms":{"dist":"const","mean":5},"error_rate":0,"max_concurrent":1000,"queue_len":1000,"fail_mode":"none","healthy":true}'; done; }
served() { for p in $1; do curl -fsS "localhost:$p/__admin/stats" | jq -r '.served'; done | paste -sd' ' -; }
share()  { awk -v b="$1" -v a="$2" 'BEGIN{n=split(b,B," ");split(a,A," ");t=0;for(i=1;i<=n;i++){d[i]=A[i]-B[i];t+=d[i]} for(i=1;i<=n;i++)printf "backend%d %d (%.1f%%)\n",i,d[i],100*d[i]/t}'; }
# One-line summary of an `sdm load http --report json --out FILE` report (the final object of the file).
summ()  { jq -s -c 'last | {sent,ok_2xx,achieved_rps,dropped_client,status_counts,errors,p50:.latency_ms.p50,p99:.latency_ms.p99,p999:.latency_ms.p999}' "$1"; }
# HAProxy per-server stats from the CSV endpoint, by column NAME (robust to version differences):
#   hastat stot,status,hrsp_5xx,chkdown,throttle
hastat() { curl -fsS 'localhost:8404/stats;csv' | awk -F, -v want="${1:-stot,status}" 'BEGIN{n=split(want,w,",")} NR==1{for(i=1;i<=NF;i++){h=$i; sub(/^# /,"",h); ix[h]=i}; next} $1=="be_app" && $2 ~ /^backend/ {line=$2; for(k=1;k<=n;k++) line=line" "w[k]"="$(ix[w[k]]); print line}'; }
# (Re)start HAProxy with an algorithm, picking up any edit to infra/haproxy/haproxy.cfg.
# --force-recreate matters: editors and `perl -pi` replace the file's inode and a running container keeps the old one.
ha_up() { HAPROXY_BALANCE="${1:-roundrobin}" docker compose -f infra/compose/haproxy.yml up -d --force-recreate haproxy && sdm util wait-http http://localhost:8404/stats --timeout 30s; }
ng_up() { docker compose -f infra/compose/nginx.yml up -d --force-recreate nginx && sdm util wait-http http://localhost:8083/stub_status --timeout 30s; }
```

Before touching any config file, save the original and restore it in each lab's cleanup:

```sh
cp infra/haproxy/haproxy.cfg "$W/haproxy.cfg.orig"
cp infra/nginx/nginx.conf    "$W/nginx.conf.orig"
```

### 0.1 Data volume guidance

The "data" in this module is request volume and client population, not rows. Every lab has a quick path (finishes
in a few minutes, enough to see the effect) and a full path (tight statistics).

| Quantity | Quick path | Full path |
|---|---|---|
| Requests per measurement | 30 s at 400-1,200 rps (12k-36k requests) | 5-10 min at 1,000-5,000 rps (0.3M-3M requests) |
| Distinct clients (Lab 6 key-space test) | 1M users: `sdm gen users --count 1m --seed 7` | 20M-100M users: `--count 20m` to `100m`, streamed to a file, `cut -d, -f1` for ids |
| Simulator events (Lab 5) | 1M arrivals | 100M arrivals (statistical error under 0.1%) |
| Canary traffic (Lab 8) | 10 min at 1,000 rps (600k) | 30 min at 2,000 rps (3.6M) |

The generators stream (constant memory), so the full path costs disk and time, not RAM. `sdm load http` is open-loop:
if `dropped_client` is non-zero the generator itself was the bottleneck (raise `--concurrency` or lower the rate),
and results at that rate are not about your system.

### 0.2 Starting and stopping the stacks

```sh
docker compose -f infra/compose/haproxy.yml up -d --build    # 4 backends + HAProxy; first run builds sdm in Docker
sdm util wait-http http://localhost:8080/ --timeout 60s
docker compose -f infra/compose/haproxy.yml down -v          # cleanup (every lab ends with this or its nginx twin)
```

---

## Lab 1: Baseline: four backends behind HAProxy and nginx

**Goal.** Establish the reference behavior: how a request is attributed to a backend, what the balancer's own stats
say, what a balancer costs in latency, and how different algorithms distribute a single-client load. You will reuse
these helpers and numbers in every later lab. (L-2, L-4.1, L-4.4)

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
docker compose -f infra/compose/nginx.yml   up -d --build
sdm util wait-http http://localhost:8080/ --timeout 60s
sdm util wait-http http://localhost:8081/ --timeout 60s
reset_backends "$HP"; reset_backends "$NP"
```

**Tasks.**

1. Send 8 requests and attribute them: `for i in $(seq 8); do curl -sI localhost:8080/ | grep -i x-backend; done`.
   Repeat against nginx (port 8081) and also read its `X-Upstream` header. Write down the order of backends.
2. Open `http://localhost:8404/stats` in a browser. Identify, for `be_app`: per-server Sessions (total), Status,
   LastChk, and the Bytes columns. Then print the same from the CSV: `hastat stot,status,lastchg,weight`.
3. Per-backend share, 20,000 requests each:
   ```sh
   B=$(served "$HP")
   sdm load http --url http://localhost:8080/ --rps 1000 --duration 20s --warmup 2s --report json --out "$W/l1-rr.json"
   A=$(served "$HP"); share "$B" "$A"; summ "$W/l1-rr.json"
   ```
   Do the same for nginx (`$NP`, port 8081).
4. Latency cost of the hop. Same rate, three targets: backend1 directly (`http://localhost:9101/`), HAProxy, nginx.
   ```sh
   for t in 9101 8080 8081; do
     sdm load http --url http://localhost:$t/ --rps 500 --duration 20s --warmup 2s --report json --out "$W/l1-hop-$t.json"
     echo "$t $(summ $W/l1-hop-$t.json)"
   done
   ```
5. Swap algorithms in HAProxy and re-run task 3 for each of `leastconn`, `source`, `random(2)`:
   `ha_up leastconn`, then `ha_up source`, then `ha_up 'random(2)'`. (HAProxy's `random(2)` draws two servers and takes
   the less loaded: the p2c algorithm of L-4.2. If your HAProxy rejects the quoted form, note it under "Tool requests"
   and skip it.)
6. Remapping cost, offline: `sdm sim shard --nodes 10 --scheme mod --keys 1m --add-node --seed 5` and again with
   `--scheme consistent --vnodes 128` and `--scheme jump`. Record the fraction of keys that move.
7. Look at one access-log line for each balancer:
   `docker compose -f infra/compose/haproxy.yml logs --tail 3 haproxy` and the same for nginx. Find the fields that
   give per-request upstream time (HAProxy timing `Tq/Tw/Tc/Tr/Tt`; nginx `urt=`).

**What to measure.** Per-backend request counts and percentage (`share`); `p50`, `p99` for direct vs proxied;
`status` and `stot` from `hastat`; fraction of keys moved per scheme.

**Expected observations.**
* Round robin: each backend 25.0% +- 0.1% (HAProxy and nginx are both strict round robin for a single sequential
  stream). Which backend is first differs between runs.
* Proxy hop cost: p50 rises by roughly 0.2-1.5 ms, p99 by 0.5-5 ms over the direct path (hardware-dependent; Docker
  Desktop's virtualized network adds most of it). Both proxies within the same order of magnitude of each other.
* `leastconn` at 5 ms service time and 1,000 rps: shares within 25% +- 3% (with equal backends, in-flight counts
  are equal on average, so it degenerates to near round robin; the difference appears in Lab 2). `source`: **one**
  backend takes ~100% because all requests share one client IP (Docker's gateway NAT address). `random(2)`: shares
  within 25% +- 2% at 20,000 requests.
* `sdm sim shard`, `--nodes 10 ... --add-node`: `mod` moves about **90.9%** of keys (only 1/11 of keys keep their node),
  `consistent` about **9.1%** (1/11, plus a little with few vnodes), `jump` about **9.1%**.

**Break it.** Stop the balancer itself: `docker compose -f infra/compose/haproxy.yml stop haproxy` while
`sdm load http --url http://localhost:8080/ --rps 500 --duration 20s` is running (start the load first, stop HAProxy
at about 8 s). Observe `errors.connect` in the report. Restart with `ha_up`, and note the time until the first
success. This is the single-point-of-failure demonstration for L-8.1.
*Expect:* every request after the stop is a connect error (about 12 s x 500 = 6,000 failures); recovery within seconds
of restart.

**Reflection.**
1. Why is `source` all-on-one here, and what real-world situation makes `ip_hash` behave this way for a large
   customer behind a corporate NAT?
2. HAProxy logs `Tw` and `Tc`; which would grow first if a backend saturated, and which if the network dropped SYNs?
3. Mod hashing moves 91% of keys on a pool change. If these keys were cache keys with a 95% hit ratio, estimate the
   hit ratio immediately after the change (hint: moved keys are cold).

**Cleanup.** Leave the stacks up if continuing to Lab 2 (`ha_up roundrobin` restores the default). Otherwise:
`docker compose -f infra/compose/haproxy.yml down -v; docker compose -f infra/compose/nginx.yml down -v`.

---

## Lab 2: Algorithms under heterogeneous backends; overload

**Goal.** Reproduce L-4.3: round robin's usable capacity is n times the weakest backend; load-aware algorithms reach
the sum. Then break the system with overload and see why bounded queues matter. (L-4.3, L-11)

**Setup.** Fleet: three fast backends (20 ms service, 8 concurrent: capacity 8/0.020 = **400 rps** each) and one
slow (100 ms, 8 concurrent: **80 rps**). Total real capacity 1,280 rps; round robin saturates at 4 x 80 = **320 rps**.

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
FAST='{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'
SLOW='{"latency_ms":{"dist":"const","mean":100},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'
for p in 9102 9103 9104; do bcfg $p "$FAST"; done; bcfg 9101 "$SLOW"
```

HAProxy's `default-server ... maxconn 200` caps each server at 200 connections, so surplus load queues inside HAProxy
(and gets a 503 after `timeout queue`, which defaults to `timeout connect`, 2 s). Note this in your write-up as a
second bounded queue in series with the backend's own.

**Tasks.**

1. **Predict.** For each of `roundrobin`, `leastconn`, `random(2)` write the expected per-backend share and the error
   fraction at offered load 200, 400, 600, 800, 1000, 1200 rps. For round robin use: error fraction = max(0, 1/4 -
   80/lambda). For leastconn, shares are proportional to 1/service time: 5:5:5:1.
2. **Sweep.** For each algorithm run the six rates (30 s each, `--warmup 5s`), capturing shares and the summary:
   ```sh
   for alg in roundrobin leastconn 'random(2)'; do
     ha_up "$alg"
     for r in 200 400 600 800 1000 1200; do
       B=$(served "$HP")
       sdm load http --url http://localhost:8080/ --rps $r --duration 30s --warmup 5s --concurrency 1024 --timeout 1s \
         --report json --out "$W/l2-$alg-$r.json"
       echo "== $alg $r"; summ "$W/l2-$alg-$r.json"; share "$B" "$(served "$HP")"
     done
   done
   ```
   (File names contain `(`; use a plain label such as `p2c` in the file name if your shell complains.)
3. Tabulate goodput (`ok_2xx / duration`), error fraction (`1 - ok_2xx/sent`), p99, and the slow backend's share.
4. Plot (or sketch) goodput vs offered load for the three algorithms. Mark 320 and 1,280.
5. Compare with a homogeneous reference: 4 backends x 8 slots at 20 ms is 32 servers with service rate 50/s:
   `sdm sim queue --arrival-rate 1200 --service-rate 50 --servers 32 --service-dist const --queue-limit 64 --duration 60s`
   (utilization 0.75). Record its drop rate and p99 sojourn. State what this reference does and does not tell you about the
   heterogeneous fleet (it is the ideal that a perfect pooled balancer approaches; the slow backend is not in it).

**What to measure.** Goodput (rps of 2xx), `status_counts` (503 vs timeouts), `latency_ms.p99`, per-backend share of
the slow backend, `hastat scur,qcur` during a run (sample it while load runs).

**Expected observations.**
* `roundrobin`: all shares 25%. Error fraction 0% up to 320 rps, about 5% at 400, 12% at 600, 15% at 800, 17% at 1000,
  18% at 1200 (each is 25% - 80/lambda). Goodput = lambda - max(0, lambda/4 - 80): about 980 rps at lambda = 1,200 and 830 at 1,000,
  even though the three fast backends are only 75% loaded (300 of 400 rps).
  p99 of successes rises toward 100 ms + queue wait (up to about 300 ms) as the slow queue fills.
* `leastconn` and `random(2)`: slow backend share about 6% (80/1280) at saturation, 4-8% in the sweep; errors under
  1% through 1,000 rps and rising only near 1,200 rps (the ceiling of 1,280 less headroom for noise). `random(2)`
  is slightly less precise than `leastconn` (slow share closer to 7-8% at low load).
* Below about 300 rps the three algorithms are indistinguishable in error rate and differ little in p99 (everything
  looks fine in demos). The crossover is the lesson. Exact error numbers are **hardware-dependent** near saturation, but
  the 25%-minus-80/lambda shape for round robin should hold within a few points.

**Break it.** Overload to 2x capacity (2,500 rps) with `leastconn`, twice: with the bounded queue (`queue_len` 16, as set)
and with an effectively unbounded one (`queue_len` 100000 on all four). Use `--timeout 1s`, 40 s duration.
```sh
for p in $HP; do bcfg $p '{"queue_len":100000}'; done   # then rerun; restore with queue_len 16
```
*Expect:* with 16, errors are mostly fast 503s, goodput holds near the 1,100-1,280 rps range, and p99 of successful
requests stays under about 300 ms. With 100000, the queue absorbs the excess so that requests wait for seconds: client
timeouts dominate, goodput **under the 1-second deadline** drops far below capacity (large fraction of the work done
is for requests that already timed out), and p99 climbs to the 1 s timeout. HAProxy's per-server `maxconn 200` limits
how bad it gets (note where `qcur` rises). Second part: lift the slow backend's protection with
`bcfg 9101 '{"max_concurrent":1000,"queue_len":1000}'` and re-run round robin at 400 rps. The 503s disappear
(accepted work is never refused) but latency of that backend's share grows; report p99 and explain the trade between
refusing early and queueing.

**Reflection.**
1. Why does the round robin failure at 400 rps show as only 5% errors while three backends sit at 25% utilization? What
   would an operator looking at fleet-average CPU conclude?
2. `leastconn` with several balancer instances (each seeing only its own connections) versus one: what changes? Which
   of the three algorithms is robust to that, and why (L-4.2)?
3. In the unbounded-queue run, which resource was wasted, and what does the client's timeout imply for admission
   control (L-11)?

**Cleanup.** `reset_backends "$HP"; ha_up roundrobin`. Final: `docker compose -f infra/compose/haproxy.yml down -v`.

---

## Lab 3: Health-check tuning: detection time, false positives, slow start

**Goal.** Measure the detection arithmetic of L-6.2 (failure to ejection takes between (fall-1) x inter and fall x inter,
recovery between (rise-1) x inter and rise x inter), find the false-positive threshold of an aggressive configuration,
and watch slow start ramp a recovered backend. (L-6.2, L-6.3, L-6.4)

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
reset_backends "$HP"; cp infra/haproxy/haproxy.cfg "$W/haproxy.cfg.orig"
ha_up roundrobin
```
Default probe: `inter 2s fall 3 rise 2`. Probes hit `GET /health`; `bcfg 9102 '{"healthy":false}'` makes backend2 fail it
while still serving normal requests.

**Tasks.**

*Part A: detection and recovery time (default config).*
1. **Predict**: range and mean of failure-to-DOWN time, and of recovery-to-UP time.
2. Write a script (any language, shell is fine) that: sleeps a random 0-2 s (to randomize the phase relative to the probe
   timer), records `t0=$(now)`, sets `healthy:false` on backend2, polls `hastat status` every 100 ms until backend2 is
   `DOWN`, prints `t1-t0`; then sets `healthy:true` and records time until `UP`. Run 10 times; compute min/mean/max.
   ```sh
   one_cycle() { sleep "0.$((RANDOM % 20))"; t0=$(now); bcfg 9102 '{"healthy":false}'
     until hastat status | grep -q 'backend2 status=DOWN'; do sleep 0.1; done; t1=$(now)
     bcfg 9102 '{"healthy":true}'
     until hastat status | grep -q 'backend2 status=UP'; do sleep 0.1; done; t2=$(now)
     echo "down=$(echo "$t1 - $t0" | bc) up=$(echo "$t2 - $t1" | bc)"; }
   ```
   (`bc` ships with macOS and most Linux distributions; the one-liner also shows the sampling you need.)

*Part B: aggressive settings and the false-positive threshold.*
3. Edit the config: `perl -pi -e 's/inter 2s fall 3 rise 2/inter 500ms fall 2 rise 2/' infra/haproxy/haproxy.cfg`; `ha_up`.
   Repeat Part A (5 cycles).
4. Simulate a stop-the-world pause with `docker pause`/`unpause` (the process is frozen; connections are accepted by the
   kernel but never answered, exactly like a long GC pause):
   ```sh
   pause_test() { before=$(hastat chkdown | grep backend2); docker pause sdm-backend2; sleep "$1"; docker unpause sdm-backend2; sleep 8
     echo "pause=$1s  before: $before  after: $(hastat chkdown | grep backend2)"; }
   for d in 0.8 1.2 1.6 2.4 4 7; do pause_test $d; done
   ```
   `chkdown` counts UP-to-DOWN transitions. Find the shortest pause that increments it, for the aggressive config and for
   the default config (restore the original, `ha_up`, repeat with `for d in 1.2 2.4 4 7 9`).

*Part C: slow start.*
5. Add `slowstart 20s` to the `default-server` line: `perl -pi -e 's/(default-server .*maxconn 200)/$1 slowstart 20s/' infra/haproxy/haproxy.cfg`
   (restore `inter 2s fall 3 rise 2` first), `ha_up leastconn`.
6. Start 400 rps for 60 s in the background (`sdm load http ... &`). At t = 10 s set `healthy:false` on backend2, wait for
   `DOWN`, then set `healthy:true`. Sample every 2 s: `hastat status,throttle` and backend2's served delta
   (`curl -s localhost:9102/__admin/stats | jq .served`).

**What to measure.** Seconds to DOWN and UP (min/mean/max); `chkdown` per pause length; backend2's request rate (per 2 s
window) after recovery; HAProxy `throttle` (percent of full weight) over time.

**Expected observations.**
* Default config: DOWN after **4-6 s** (mean about 5 s); UP after **2-4 s** (mean about 3 s). Add the probe's own
  round trip (milliseconds) and the 100 ms polling granularity.
* Aggressive config: DOWN after 0.5-1.0 s (mean 0.75 s), UP after 0.5-1.0 s. The pause test shows ejection for pauses of
  roughly 1-2 s (hardware-dependent; you are finding where fall x inter + probe timeout falls), while the default config
  tolerates pauses up to about 4-6 s. So the aggressive settings convert a 1-2 s GC pause into a lost backend, and
  with round robin plus a busy fleet, the survivors take its share.
* Slow start: during the 20 s after UP, `throttle` climbs from a low value toward 100%, and backend2's request rate
  ramps up roughly linearly rather than jumping to 100 rps (25% of 400) at once. With `leastconn` and no slow start,
  the freshly recovered backend, having zero connections, would receive a disproportionate share immediately (compare by
  removing the `slowstart` token and repeating).

**Break it.** Simulate a shared-dependency failure behind a "deep" health check: `for p in $HP; do bcfg $p '{"healthy":false}'; done`
while sending 300 rps. Time how long until HAProxy has all four servers DOWN and what the clients see. *Expect:* after
4-6 s every request gets HAProxy's own `503` (no server available) even though all four backends are happily serving
normal traffic (they are, in fact, still able to answer `/`: verify with `curl localhost:9101/`). This is the "deep
health check cascade" of L-6.3. Then design the fix on paper: what would panic mode do here, and what would you change
about what `/health` means?

**Reflection.**
1. At what probe interval does a pool of 200 backends and 20 balancer instances begin to cost real traffic? (Compute
   probes per second.)
2. Why must `rise` usually be at least `fall` for overloaded (flapping) backends?
3. Part B showed false ejection at a pause that the default config tolerates. What is the cost of the default's slower
   detection, in failed requests, at 2,000 rps and n = 4? (Use L-6.2: 500 rps share x 4-6 s.)

**Cleanup.** `cp "$W/haproxy.cfg.orig" infra/haproxy/haproxy.cfg; ha_up roundrobin; reset_backends "$HP"`; then
`docker compose -f infra/compose/haproxy.yml down -v`.

---

## Lab 4: Kill a backend under load; measure the error window

**Goal.** Verify `failed = (lambda/n) x detection time` (L-6.2), see how a crash that resets connections differs from one that
black-holes them, and show that passive checks plus retry collapse the window to roughly one request. (L-6.1, L-6.2, L-14)

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build; docker compose -f infra/compose/nginx.yml up -d --build
for p in $HP $NP; do bcfg $p '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'; done
cp infra/haproxy/haproxy.cfg "$W/haproxy.cfg.orig"; ha_up roundrobin
```
Capacity: 4 x 400 = 1,600 rps. Use lambda = 1,000 rps (rho = 0.625) for the main runs.

**Tasks.**

*Part A: crash with connection resets, HAProxy, active checks only.*
1. **Predict**: failures = (1000/4) x [(3-1) x 2, 3 x 2] s = 250 x [4, 6] = **1,000-1,500** (HAProxy marks it down after
   3 failed probes; `fail_mode: reset` makes `/health` fail too).
2. Run 60 s of load in the background, inject at t = 25 s (warmup 5 s counts toward the clock), compare per-server counters:
   ```sh
   hastat stot,hrsp_5xx,econ,eresp > "$W/l4a-before.txt"
   sdm load http --url http://localhost:8080/ --rps 1000 --duration 60s --warmup 5s --timeout 2s --interval 1s \
       --report json --out "$W/l4a.json" &
   sleep 25; bcfg 9103 '{"fail_mode":"reset"}'; T0=$(now)
   until hastat status | grep -q 'backend3 status=DOWN'; do sleep 0.1; done; echo "down after $(echo "$(now) - $T0" | bc) s"
   wait; hastat stot,hrsp_5xx,econ,eresp > "$W/l4a-after.txt"; summ "$W/l4a.json"
   ```
3. Failed requests = `sent - ok_2xx` (also `hrsp_5xx` for backend3 in the stats). Locate the failure burst in the per-interval
   records of the report (`jq -c . "$W/l4a.json" | head -3` to see the key names, then plot errors per second).

*Part B: tune the window.* Set `inter 500ms fall 2 rise 2` (as in Lab 3) and repeat Part A. **Predict** 250 x [0.5, 1.0] =
125-250.

*Part C: passive plus retry, HAProxy.* Add to the `defaults` section: `retry-on conn-failure empty-response` and
`option redispatch 1` replacing the bare `option redispatch` (and keep `retries 2`), restore `inter 2s fall 3 rise 2`,
`ha_up roundrobin`, repeat Part A. Retries on `empty-response` apply to idempotent requests (GET) in HAProxy.

*Part D: nginx.* Run the same injection at `localhost:8081` with `$NP` ports and the stock config (passive: `max_fails=3
fail_timeout=5s`, `proxy_next_upstream error timeout http_502 http_503`, tries 2). Use backend admin port 9113 for the injection.

*Part E: black hole instead of reset.* Stop backend3 abruptly: `docker kill sdm-backend3` at t = 25 s (HAProxy config as in
Part A). Compare error types in `errors{timeout,connect,reset,other}` and `status_counts`. Bring it back:
`docker compose -f infra/compose/haproxy.yml up -d backend3`.

**What to measure.** Failed requests; the time series of errors per second; time to DOWN; `errors.*` breakdown;
for nginx, the number of requests whose `X-Upstream` header lists two addresses (a retry happened):
`curl -sI localhost:8081/ | grep -i x-upstream` samples it, and the access log has `up=` with comma-separated addresses.

**Expected observations.**
* Part A: 1,000-1,500 failures (**hardware-dependent only by the +- probe round trip**); burst length 4-6 s at about 250
  errors/s, almost all `502` (reset after connect). Run it three times: the number scatters uniformly inside the range
  because the injection time is uniform within the probe cycle.
* Part B: 125-250 failures.
* Part C: single digits to a few tens of failures (a request is retried to a different server; some requests exhaust retries
  because round robin can pick the dead one again before it is ejected: with `redispatch` on every retry the
  chance that all three attempts hit the dead server is small but non-zero). The window is no longer the probe time.
* Part D: near zero failures visible to the client (0-10), though `urt=` shows doubled upstream times for the retried
  requests and the dead server is skipped for 5 s after 3 failures.
* Part E: the failure pattern shifts from fast 502s toward slower failures bounded by `timeout connect 2s` and the client
  `--timeout 2s`: expect `errors.timeout` or 503/504 bursts and p99 near 2 s during the window. Behavior of a killed
  container's IP on Docker Desktop (RST vs silence) is **platform-dependent**: report which you saw.

**Break it.** N+1 math: set lambda to 1,280 rps (rho = 0.8 of 1,600) with all four healthy, then kill backend3 (fail_mode
reset, Part C config so ejection is fast). Survivors now see 1,280/3 = 426.7 rps against 400 capacity: rho = 1.067. *Expect:*
after ejection, backend 503s (queue full) at about (426.7 - 400)/426.7 = 6.3% of all traffic until you restore capacity;
latency of the survivors rises toward queue_len/8 x 20 ms = 40 ms of queue wait. Restore backend3 (`bcfg 9103 '{"fail_mode":"none"}'`)
and watch the errors vanish after `rise` probes.

**Reflection.**
1. Part C shrinks the window by retrying, yet retries are one of the amplifiers in Lab 7. State exactly the property
   (idempotent, connection-level failure, bounded attempts, different server) that keeps this retry safe.
2. Why does nginx show near-zero failures here without active checks, and what would it not catch (think: a backend that
   returns 500 for every request, or one that is merely very slow)?
3. If you needed the same zero-error behavior for `POST /orders`, what extra mechanism would you require?

**Cleanup.** `cp "$W/haproxy.cfg.orig" infra/haproxy/haproxy.cfg; ha_up roundrobin; reset_backends "$HP"; reset_backends "$NP"`;
`docker compose -f infra/compose/haproxy.yml down -v; docker compose -f infra/compose/nginx.yml down -v`.

---

## Lab 5: Power of two choices in a simulator you write, checked against `sdm sim queue`

**Goal.** Rebuild the two results of L-4.2 and L-4.3 from scratch: the exponential improvement of two random choices in
balls-into-bins, and the gap between random, round robin, power-of-two and join-shortest-queue (JSQ) at high utilization;
then reproduce the herding failure of stale information. Validate your simulator against `sdm sim queue`. (L-4.2, L-4.3)

**Setup.** No containers. You write two small programs in any language. Specifications (behavior only):

* `binsim --n N --d D --seed S` prints one integer: the maximum bin count after throwing N balls into N bins, each ball
  into the least-loaded of D bins drawn uniformly with replacement (ties: first drawn). Deterministic given the seed.
* `lbsim --servers N --rho R --policy rand|rr|jsq|p2c --stale T --arrivals A --seed S` runs a discrete-event simulation:
  Poisson arrivals at rate `R x N` (service rate per server = 1, so times are in units of mean service time), N FIFO
  single-server queues with exponential service, the chosen routing policy, and prints one line
  `policy mean_sojourn p99_sojourn` over A arrivals after discarding the first 10%. With `--stale T` (T > 0) the policy sees
  queue lengths as they were at the last multiple of T (a snapshot refreshed every T time units); `jsq` takes the minimum
  of the snapshot (ties: lowest index), `p2c` the smaller of two random snapshot entries. `rr` and `rand` ignore the snapshot.

**Tasks.**

1. **Balls and bins.** Run `binsim` for n = 100, 1,000, 10,000, 100,000 with d = 1, 2, 3 and seeds 1-5. Report the median max
   load per cell. **Predict** first: Theta(ln n / ln ln n) for d = 1; ln ln n / ln 2 + O(1) for d >= 2.
2. **Queue validation.** With `lbsim --servers 1 --rho 0.9 --policy rand` your mean sojourn must match `M/M/1` = 10.0. Check
   `sdm sim queue --arrival-rate 900 --service-rate 1000 --servers 1 --duration 600s --service-dist exp` (the tool reports in
   seconds; multiply by 1,000 to get service-time units, expect 0.010 s). Then `--servers 8 --arrival-rate 7200`: pooled
   M/M/8, mean sojourn 1.88 service times (0.00188 s). Your `jsq` at 8 servers must land between that bound and p2c.
3. **Policy comparison.** `lbsim --servers 8 --rho 0.9 --arrivals 5000000` for all four policies, seed 1, then seeds 2 and 3.
4. **Utilization sweep.** For `rand` and `jsq`, rho in 0.5, 0.7, 0.8, 0.9, 0.95, 0.99 at 8 servers. Plot mean sojourn vs rho.
   Check `rand` against 1/(1 - rho).
5. **Herding.** `jsq` and `p2c` at 8 servers, rho 0.9, with `--stale 0` (fresh), 1 and 5 (service times).

**What to measure.** Max bin load; mean and p99 sojourn in service-time units; for task 5, the ratio of stale to fresh mean
sojourn per policy.

**Expected observations.** (Single-run values, +- 10% at 5M arrivals; bins values are exact-shape, +- 1.)
* Bins, median max load over seeds 1-5 (+-1): d = 1: about 5 (n = 100), 5 (1,000), 6-7 (10,000), 7-8 (100,000). d = 2: 3, 3, 3, 3-4.
  d = 3: 2, 2, 3, 3. The d = 1 to d = 2 step is the large one; d = 3 barely helps.
* Mean sojourn at 8 servers, rho 0.9: `rand` about **10.0** (it *is* eight independent M/M/1 queues), `rr` about **5-6**
  (smoother arrivals per queue), `p2c` about **3.2**, `jsq` about **2.1** (just above the pooled M/M/8 bound 1.88).
  p99: roughly 38 (`rand`), 30 (`rr`), 12 (`p2c`), 8 (`jsq`).
* Sweep: at rho = 0.5 `rand` is 2.0 and `jsq` about 1.0 (an absolute gap of one service time); at 0.9 the gap is about 8, at 0.99 about 90+.
  `rand` follows 1/(1 - rho): 2, 3.3, 5, 10, 20, 100.
* Herding: with snapshots refreshed every 1 service time, `jsq` degrades to about **5** (from 2.1) and at 5 service times to
  about **17**, worse than round robin, because every arrival in the interval picks the same stale minimum. `p2c` degrades
  only mildly (about 3.5 at T = 1 and about 4.5 at T = 5).

**Break it.** Make the information *very* stale and heterogeneous: `--stale 20` with `jsq`, and then add a server that
joins empty in the middle of the run (extend `lbsim` with `--join-at T` if you like). Show that "pick the minimum" sends
the entire arrival stream to the new empty server until the snapshot refreshes. This is the new-backend problem that
slow start (Lab 3 Part C) exists to solve.

**Reflection.**
1. Why does p2c need so little extra state compared with JSQ, and why is that the *reason* it resists herding?
2. If you run 20 independent balancers each with local in-flight counts (no shared state), which of your policies still
   works, and what does each balancer's local count estimate?
3. At rho = 0.99 and 8 servers the pooled system is still stable. What does `sdm sim queue --queue-limit 20` show about drop
   rate, and how does that connect to load shedding?

**Cleanup.** None (no containers). Keep your simulators; the project uses them to cross-check the balancer's algorithms.

---

## Lab 6: Rate limiters: token bucket and sliding window, burst behavior

**Goal.** Implement per-client limiters as a small HTTP service, then verify with `sdm load` the invariants of L-10:
a token bucket admits at most B + r x T, a fixed window admits up to 2x the limit across a boundary, a sliding window counter
does not, `Retry-After` is exact, one client cannot hurt another, and per-instance local state silently multiplies the
limit by the number of instances. (L-10.1 to L-10.4)

**Setup.** No containers required (optional Redis variant at the end). Write a service (any language) meeting this spec:

* `GET /api` with header `X-Client-Id: <id>` (or query parameter `?client=<id>` if the header is absent; absent both: client id `anon`).
* Config by command-line or environment (your choice): `--algo token|fixed|sliding`, `--rate R` (tokens per second for `token`;
  limit per window for `fixed` and `sliding`), `--burst B` (token bucket capacity), `--window W` (window length for `fixed` and
  `sliding`, default 10 s), `--ttl` (idle keys are forgotten after this many seconds, default 120).
* Admitted: `200` with JSON `{"remaining": <number>}`. Rejected: `429` with header `Retry-After: <integer seconds, at least 1>`
  and header `X-Retry-After-Ms: <integer milliseconds, exact>`. Fixed windows are aligned to multiples of `W` seconds of Unix
  time. Sliding uses the sliding-window-counter formula `prev x (1 - elapsed_fraction) + cur`.
* `GET /__stats` returns `{"keys": <number of tracked clients>, "admitted": N, "limited": N}`.
* Listens on the port given by `--port` (this lab uses 8200 and 8201).

**Tasks.**

1. **Token bucket accuracy.** Start `--algo token --rate 50 --burst 100 --port 8200`. One client at 3x the rate for 20 s:
   ```sh
   sdm load http --url http://localhost:8200/api --header "X-Client-Id: alice" --rps 150 --duration 20s --report json --out "$W/l6-tb.json"
   summ "$W/l6-tb.json"
   ```
   **Predict** admitted = B + r x T = 100 + 50 x 20 = **1,100** (sent 3,000).
2. **Isolation.** Run two loads simultaneously for 20 s with the same service: `heavy` at 500 rps and `polite` at 20 rps
   (below its 50 rps rate). Record each client's 429 count.
3. **Retry-After.** Exhaust a client (`for i in $(seq 120); do curl -s -o /dev/null -H 'X-Client-Id: bob' localhost:8200/api; done`),
   then read the headers (`curl -si -H 'X-Client-Id: bob' localhost:8200/api`). Sleep exactly `X-Retry-After-Ms` and retry: must succeed.
   Sleep half of it and retry: must be 429 again with a smaller remaining wait. With rate 50 and an empty bucket, one token takes 20 ms.
4. **Boundary burst.** Restart with `--algo fixed --rate 100 --window 10`. Start a moment before a multiple of 10 s of Unix
   time and send 200 rps for 1 s (about 100 requests before the boundary, 100 after):
   ```sh
   until [ "$(perl -MTime::HiRes=time -e '$t=time; printf "%d", ($t-10*int($t/10))*10')" -ge 95 ]; do sleep 0.01; done   # exits when (t mod 10) is in [9.5, 10)
   sdm load http --url http://localhost:8200/api --header "X-Client-Id: carol" --rps 200 --duration 1s --report json --out "$W/l6-fixed.json"
   ```
   Repeat with `--algo sliding`. Count admitted.
5. **Key space (quick path).** Generate ids and a path file:
   ```sh
   sdm gen users --count 1m --seed 7 --no-header --out "$W/users.csv"
   cut -d, -f1 "$W/users.csv" | awk '{print "/api?client=u" $1}' > "$W/clients.paths"
   sdm load http --url http://localhost:8200 --path-file "$W/clients.paths" --rps 5000 --duration 60s --report json --out "$W/l6-keys.json"
   curl -s localhost:8200/__stats
   ```
   Full path: `--count 20m` (the path file is about 400 MB; generate with `--out -` piped into `awk` rather than keeping the CSV). Sample the
   service's resident memory every 10 s (`ps -o rss= -p <pid>`) during and after the run.

**What to measure.** Admitted count per scenario; 429 count per client; Retry-After error (your wait vs actual need);
admitted in the 1 s burst for `fixed` and `sliding`; `keys` and RSS vs time.

**Expected observations.**
* Task 1: `ok_2xx` of **1,100 +- 2%** (the first second admits about 100 + 50 = 150, afterwards about 50/s). Latency unaffected
  by the limiting (rejections are cheap).
* Task 2: `heavy` admitted about 1,100 of 10,000 sent (bucket 100 + 50 x 20), `polite` **0** rejections (it stays under its rate; its own
  bucket is separate). If `polite` sees 429s, your key derivation or locking is wrong.
* Task 3: waiting `X-Retry-After-Ms` succeeds; waiting half fails; `Retry-After` is an integer >= 1 s and so overstates the real wait of
  about 20 ms, which is why a millisecond header is useful.
* Task 4: `fixed` admits **190-200** of 200 (about 100 before and 100 after the boundary, minus requests sent before your loop exited: up to 2x the limit in
  one second); `sliding` admits about **100-115** (after the boundary the previous window's weight 1 - elapsed_fraction is still about 0.95, so only a few more fit). The difference
  between the two is the lesson of L-10.1.
* Task 5: with TTL eviction, `keys` plateaus (at 5,000 rps for 60 s with 1M ids you see roughly 250,000 distinct ids, then older ones expire
  after the TTL); RSS grows with `keys` and then flattens. **Without** eviction RSS grows linearly with distinct ids until the run ends
  (hardware-independent shape; slope depends on your implementation, typically 50-200 bytes per key).

**Break it.** (a) *Local state multiplies the limit.* Start a second instance on 8201 with the same config (`--algo token --rate 50 --burst 100`).
Send one client's traffic split evenly between the two (two parallel `sdm load` runs of 75 rps each for 20 s). Total admitted for that
one client: about 2 x 1,100 = **2,200**, double the intended limit. (b) *Restart forgets.* Exhaust a client, kill and restart the service,
and show the client immediately gets a full burst again. State what a Redis-backed limiter changes and what new failure mode it adds
(fail open or closed).
*Optional Redis variant:* `docker compose -f infra/compose/redis.yml up -d`; implement the token bucket as one atomic Lua script (read tokens and
timestamp, refill, take, write, set expiry) so that both instances share state; rerun (a): total admitted returns to about 1,100.
`docker compose -f infra/compose/redis.yml down -v` when done.

**Reflection.**
1. Why is a millisecond-resolution retry hint better than integer seconds, and what must clients add to it (jitter)?
2. Which algorithm would you use for login attempts (small, high-value limits), for a per-minute public API quota at 10M keys, and for
   protecting a fragile downstream with smooth output? (L-10.1 table)
3. What is your limiter's behavior if the system clock jumps backward by 1 minute? Make it explicit in your service's docs.

**Cleanup.** Stop your services; `rm -f "$W/users.csv" "$W/clients.paths"` (large files); `docker compose -f infra/compose/redis.yml down -v` if used.

---

## Lab 7: Retry storm reproduction and the retry budget

**Goal.** Reproduce L-14.1: a chain of d layers each retrying a times multiplies load on the bottom service by up to a^d and can keep a
healthy service down after the trigger is gone (metastable failure); then remove the storm with a retry budget and one-layer retries;
finally show the timeout-versus-orphaned-work variant. (L-14.1, L-14.2)

**Setup.** Write one program, `retryproxy`, spec'd by behavior (any language):

* `retryproxy --listen :P --upstream HOST:PORT --attempts A --attempt-timeout 500ms --budget none|R --backoff none|jitter:BASE`
* Forwards `GET` requests to the upstream and returns its response. An attempt fails on connection error, timeout, or upstream `5xx`. On
  failure, if attempts remain **and** the budget allows, it retries (sleeping `random(0, BASE x 2^k)` first when `--backoff jitter`); otherwise
  it returns the last failure (`502`). `--budget R` (for example `0.1`) allows a retry only if retries made in the last 10 s are below `R` x
  requests received in the last 10 s (plus 10 free retries per second so a quiet system can still retry).
* `GET /__stats` returns `{"requests_in": N, "attempts_out": N, "retries": N, "budget_denied": N}` (cumulative).

Topology: `sdm load` -> proxy1 (:9401) -> proxy2 (:9402) -> proxy3 (:9403) -> `sdm backend --port 9300`. Backend capacity is
8/0.020 = **400 rps**; base load is **250 rps** (rho = 0.625).

```sh
sdm backend --port 9300 --name db & 
bcfg 9300 '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":8,"queue_len":16,"error_rate":0}'
# three retryproxy processes, each --attempts 3 --attempt-timeout 500ms --budget none --backoff none, chained 9401->9402->9403->9300
```

**Tasks.**

1. **Predict** the attempts per second reaching the backend while it fails everything, for a = 3, d = 3 (27 x 250 = **6,750/s**) and
   for the same chain with `--budget 0.1` everywhere (at most 1.1x per layer, compounding to 1.1^3 = 1.33x, so about **333/s**; the 10 free retries per
   second per layer add a few).
2. **Baseline.** 120 s at 250 rps: `sdm load http --url http://localhost:9401/ --rps 250 --duration 120s --timeout 3s --interval 1s --report json --out "$W/l7-base.json"`.
   Expected: 0 errors, `attempts_out` at proxy3 about 250/s.
3. **Storm.** Repeat the run. At t = 30 s set the backend to fail: `bcfg 9300 '{"error_rate":1.0}'`; at t = 50 s clear it: `bcfg 9300 '{"error_rate":0}'`.
   Every second sample `curl -s localhost:9403/__stats` and compute the delta of `attempts_out` (rate to the backend). Also note per-second
   `ok_2xx` from the load report.
4. **Fix 1: budget.** Same experiment, `--budget 0.1` on all three proxies.
5. **Fix 2: one layer only.** `--attempts 1` on proxy1 and proxy2, `--attempts 3 --budget none` on proxy3 (retry adjacent to the failing hop).
6. **Fix 3: jitter.** Back to no budget, but `--backoff jitter:50ms`; compare how long the storm lasts.

**What to measure.** Backend-facing attempt rate per second (the amplification = rate / 250); client success rate per second; **time from
clearing the fault to success rate back above 99%** (recovery time); `budget_denied` count.

**Expected observations.**
* Task 3: during the 20 s fault the backend-facing rate jumps to several thousand per second (up to about 6,750; limited in practice by the
  500 ms timeouts and the bounded queue, which turn most attempts into 503s) and client success drops to about 0%.
  **After clearing the fault** the system may *not* recover on its own: backend-facing rate stays far above 250/s and client success stays low
  for tens of seconds or indefinitely, because queue-full 503s keep triggering retries. This persistence is the metastable state. It is
  **hardware- and timing-dependent**: if yours recovers within 5 s, lengthen the fault to 40 s or raise base load to 300 rps (rho 0.75) and try again.
* Fix 1: attempt rate at most about 330-400/s even during the fault; success returns to > 99% within about 2-3 s of clearing it. Fix 2: peak
  amplification 3x (about 750/s), recovery within a few seconds (the backend, at 400 rps capacity, sheds the excess for a short period and then
  recovers). Fix 3: reduces peak rate (retries spread over time) but without a budget the total work is similar; the storm shortens, not disappears.

**Break it.** The *slow* dependency variant, the one that fools error-only budgets: restore Task 3's baseline, then
`bcfg 9300 '{"latency_ms":{"dist":"const","mean":800}}'` (above the 500 ms attempt timeout) for 30 s and then back to 20 ms. Every attempt times out,
the proxies retry, and the backend keeps working on abandoned requests (it has no cancellation), so its effective load is a^d times 250 while it
returns no useful work. *Expect:* the backend's `served` counter and in-flight stay saturated after the latency is restored, until the backlog of
orphaned requests drains. Measure drain time. State which design rule is violated (timeouts must nest, L-14.2, and the budget must count
timeouts as failures).

**Reflection.**
1. Why does a retry budget bound amplification to (1 + R) per layer (1.33x at three layers for R = 0.1) instead of 27x, and why does the "10 free retries per second" matter at low traffic?
2. Retrying at the layer adjacent to the failing hop vs the outermost layer: which one is better for the user's deadline, which for the dependency?
3. What would hedging (L-14.3) do to this experiment, and why is it unsafe to enable during overload?

**Cleanup.** Kill the proxies and the backend (`kill %1` etc.). No containers to remove.

---

## Lab 8: Canary rollout with weights, including a bad canary

**Goal.** Run a weighted canary through HAProxy, implement a statistical gate, and test its detection power on a catastrophic regression
(caught in seconds) and a subtle one (needs about 23,000 canary requests). (L-13)

**Setup.** `backend1-3` are stable, `backend4` is the canary. Stable error rate 0.1%, canary error rate to be set per task.

```sh
docker compose -f infra/compose/haproxy.yml up -d --build; reset_backends "$HP"
for p in $HP; do bcfg $p '{"latency_ms":{"dist":"const","mean":5},"error_rate":0.001}'; done
cp infra/haproxy/haproxy.cfg "$W/haproxy.cfg.orig"
# 5%: weights 19,19,19 for stable and 3 for the canary -> 3/60 = 5.0%
perl -pi -e 's/^(\s+server backend[123] \S+)$/$1 weight 19/; s/^(\s+server backend4 \S+)$/$1 weight 3/' infra/haproxy/haproxy.cfg
ha_up roundrobin; grep -n 'server backend' infra/haproxy/haproxy.cfg
# To change weights later: perl -pi -e 's/weight \d+/weight 33/ if /backend[123] /; s/weight \d+/weight 1/ if /backend4 /' infra/haproxy/haproxy.cfg; ha_up roundrobin
```
(Errors are injected as backend `500`s; HAProxy counts them under `hrsp_5xx`. The stock config has `retries 2` but retries only connection
failures, so these 500s reach the client and the counters.)

**Tasks.**

1. **Share check.** 20,000 requests at 1,000 rps; per-server `stot` deltas (`hastat stot`). **Predict** canary share = 3/60 = 5.0%. Then set weights
   33,33,33 and 1 (1%) and re-check.
2. **The gate** (you write it; any language, awk is enough). Every 10 s read `hastat stot,hrsp_5xx` and keep cumulative counts: canary `(n_c, e_c)`
   and stable `(n_s, e_s)`. Decision: if `n_c >= 500` and the one-sided two-proportion z-score
   `z = (p_c - p_s) / sqrt(p x (1-p) x (1/n_c + 1/n_s))` (with pooled `p = (e_c+e_s)/(n_c+n_s)`) exceeds **2.33**, print `ABORT` with the time
   and counts and set the canary weight to 0 (HAProxy has no runtime socket in this stack: abort by printing the instruction, or by
   `perl -pi` on the config plus `ha_up`); otherwise print `OK`.
3. **Catastrophic canary.** `bcfg 9104 '{"error_rate":0.2}'`, run 1,000 rps for 5 min at 5%. Record time to `ABORT`.
4. **Subtle canary at 5%.** `bcfg 9104 '{"error_rate":0.002}'` (0.1% -> 0.2%). Run 10 min at 1,000 rps. **Predict** n = (1.96 + 0.84)^2 x
   (p1 q1 + p2 q2) / (p2 - p1)^2 = 7.84 x (0.000999 + 0.001996)/0.000001 = **23,481** canary requests = 23,481/50 = **470 s** (two-sided 5%, 80% power). Your gate is one-sided at z > 2.33, which needs
   (2.33 + 0.84)^2 x 0.002995 / 0.000001 = **30,100** requests = **602 s** for the same power.
   Record time to `ABORT` (if any). Repeat three times (or 20 times on the full path; the gate script can reset counters by reading baselines).
5. **Subtle canary at 1%.** Same regression, weights 33/33/33/1, 10 min. Predict canary requests in 10 min (6,000) and detection power (about 20%).

**What to measure.** Canary and stable request counts and errors; time to ABORT; detection rate over repeated runs; the false-abort rate with
`error_rate` 0.001 on both pools (run the gate for 10 min on identical pools, expect about 1% false abort with the 2.33 threshold if you check only at
the end, higher if you test continuously: note this "peeking" problem).

**Expected observations.**
* Task 1: weighted round robin is deterministic: exactly 5.0% (1,000 of 20,000) and 1.0%. (A *random* weighted choice would give 1,000 +- 31.)
* Task 3: ABORT at the first or second check, i.e. **10-20 s** (500 canary requests need 10 s at 50 rps; 100 errors vs 0.1% baseline is z far above 10).
* Task 4: detection scatters between about **3 and 12 minutes**, median near 8-10; roughly 65-80% of runs abort within 10 min and the rest miss
  within that window (this is what "80% power" means: about 1 in 5 misses even at the planned sample size). Early aborts also occur by luck. Peeking inflates the false-positive rate, and you should observe a
  non-zero false abort in the identical-pool run if you repeat enough.
* Task 5: most 10-minute runs **never** abort (power about 20%). A 1% canary on 1,000 rps detects only catastrophic regressions.
Numbers in tasks 4 and 5 vary run to run by design (the injected errors are random); they are statistical, not hardware-dependent.

**Break it.** Make the canary bad in a way the error-rate gate cannot see: `bcfg 9104 '{"error_rate":0.001,"latency_ms":{"dist":"const","mean":150}}'`
(latency regression 5 ms -> 150 ms). Show that your gate says OK forever, then extend the gate to compare `p99` using HAProxy's per-server
response time (`rtime` in the stats CSV is the average response time of the last 1,024 requests, in ms) and abort when canary `rtime` > 2x stable.
*Expect:* the error gate misses it; the `rtime` gate aborts within the first 10 s check.

**Reflection.**
1. Detection power depends on canary fraction x traffic x duration. For a service with 100 rps total, what is the smallest regression
   (error rate from 0.1%) that a 10% canary can detect in 30 minutes at 80% power?
2. Why compare canary against a *simultaneous* baseline, not yesterday's numbers?
3. A user-hash cohort router keeps each user on one version. What does that cost in statistical terms compared with per-request weights (hint: independence)?

**Cleanup.** `cp "$W/haproxy.cfg.orig" infra/haproxy/haproxy.cfg; ha_up roundrobin; reset_backends "$HP"`; `docker compose -f infra/compose/haproxy.yml down -v`.

---

## Lab 9: Connection draining: zero-error deploy versus naive restart

**Goal.** Demonstrate the draining protocol of L-6.5 by comparing three ways of removing a backend under load: abrupt kill, "fail readiness then
kill when detected" (the Kubernetes race in miniature), and full drain (stop new, finish in-flight, then terminate). (L-6.5)

**Setup.** Requests take 200 ms so that there is always work in flight: 400 rps x 0.2 s = 80 in flight across the fleet, about 20 per backend.

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
for p in $HP; do bcfg $p '{"latency_ms":{"dist":"const","mean":200},"max_concurrent":100,"queue_len":100,"error_rate":0,"fail_mode":"none","healthy":true}'; done
printf '/work?ms=200\n' > "$W/work.paths"; ha_up roundrobin
run_load() { sdm load http --url http://localhost:8080 --path-file "$W/work.paths" --rps 400 --duration 45s --warmup 5s --timeout 2s --report json --out "$W/$1.json"; }
revive() { docker compose -f infra/compose/haproxy.yml up -d backend3; sdm util wait-http http://localhost:9103/health --timeout 30s
           bcfg 9103 '{"latency_ms":{"dist":"const","mean":200},"max_concurrent":100,"queue_len":100,"healthy":true}'; sleep 8; hastat status | grep backend3; }
```

**Tasks.** For each scenario start `run_load <name> &`, wait 20 s, perform the action, `wait`, then `summ "$W/<name>.json"`. Run each three times.

* **A: abrupt.** `docker kill sdm-backend3`.
* **B: readiness flips, kill at once.** `bcfg 9103 '{"healthy":false}'; docker kill sdm-backend3` (the balancer has not yet noticed).
* **C: detected, but in-flight not awaited.** `bcfg 9103 '{"healthy":false}'`, poll until `hastat status | grep -q 'backend3 status=DOWN'`, then `docker kill sdm-backend3` immediately.
* **D: full drain.** `bcfg 9103 '{"healthy":false}'`; wait until HAProxy shows backend3 `DOWN`; then poll
  `curl -s localhost:9103/__admin/stats | jq .in_flight` until it is `0` (cap the wait at 30 s); only then `docker kill sdm-backend3`
  (or `docker stop`).
* Run `revive` between scenarios.

**What to measure.** Failed requests (`sent - ok_2xx`), the `status_counts` mix (502 vs 503), the time from the action to backend3 `DOWN`,
`in_flight` at the moment of the kill.

**Expected observations.**
* A and B: about share x detection window plus the in-flight loss: 100 rps x [4, 6] s = **400-600** failures, plus about 20 killed in flight
  (**420-620**); B is no better than A because killing is what matters, not the flag.
* C: the 4-6 s window is gone (new traffic had already moved), leaving only the in-flight requests at the kill: **about 0-25**
  (requests in flight to backend3 when it died; the number scales with share x request time = 100 x 0.2 s = 20).
* D: **0** failures; the request rate seen by backend3 falls to zero within the detection time and `in_flight` goes to 0 within 0.2-0.4 s after.
* Detection time itself is **4-6 s** (as in Lab 3) in all four, which is exactly why real systems pair the readiness flip with a pre-stop sleep
  longer than the detection time (Kubernetes `preStop`, L-6.5).

**Break it.** Add the keep-alive race and long requests: change the load to `/work?ms=3000` (3 s requests; set `--timeout 5s`), run D with an
in-flight wait cap of 1 s. Requests longer than your drain deadline are cut. Observe the failures and decide the deadline policy: deadline >= p99.9
service time, otherwise accept truncating. Then reverse the order (wait for `in_flight` to reach 0 *first*, then flip readiness and kill at once) and show that failures return: new
requests keep arriving during the 4-6 s detection time. Explain why the order is "stop new traffic, then wait".

**Reflection.**
1. In Scenario D, HAProxy needed 4-6 s to notice `healthy:false`. What are the three ways to make a drain command effective
   immediately (hint: runtime API "drain" state, weight 0, removing from DNS/service discovery) and what does each one still need to wait for?
2. Kubernetes removes the endpoint and sends SIGTERM concurrently. Draw the timeline and compute failures for 200 rps per pod and a 5 s endpoint
   propagation time with and without a 10 s `preStop` sleep.
3. How would you drain 60,000 WebSocket connections from a pod (L-15) without a reconnect storm?

**Cleanup.** `revive` if backend3 is down, `reset_backends "$HP"`, `rm -f "$W/work.paths"`, `docker compose -f infra/compose/haproxy.yml down -v`.

---

## Tool requests

Capabilities that would make these labs sharper but do not exist in `tools/CONTRACT.md`. Not invented here; listed for the toolbox maintainers.

1. `sdm backend`: serve `200` for any path (so `sdm gen trace` replays can run through a balancer), and echo selected request headers (for
   example `X-Client-Id`) in the response body.
2. `sdm backend`: a documented JSON schema for `GET /__admin/stats` (`served`, `in_flight`, `queue_depth`, `rejected`, and counts of 5xx produced by
   `error_rate`); also confirm that `fail_mode: hang` can be reverted at runtime (Lab 3 uses `docker pause` instead).
3. `sdm load http`: report counts of response header values (for example per-`X-Backend` counts) so per-backend share needs no side channel;
   a documented per-interval JSON schema (Lab 4 asks the learner to discover the key names).
4. `sdm load http`: a way to vary a header per request (for example `--header-file F`, one value per line, picked uniformly) so that many-client
   rate-limit tests do not need query-string ids; and a `--start-at EPOCH` flag to align load to wall-clock boundaries (Lab 6 task 4 uses a shell loop).
5. `infra/haproxy/haproxy.cfg`: a `stats socket` with admin level and a documented way to use the runtime API (`set server ... state drain`,
   `set server ... weight`) from the host, so Labs 8 and 9 can change weights and drain without a config edit and container recreation.
6. `infra/compose/haproxy.yml`: an optional `canary` profile with weights taken from environment variables.
