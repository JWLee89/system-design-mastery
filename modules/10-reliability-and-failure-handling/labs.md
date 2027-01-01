# Module 10 labs: Reliability and failure handling

Eleven labs. Labs 1-4 build a small call chain and reproduce the amplification mechanisms from the lesson (arithmetic, retries, metastable overload, cascades) and then fix them one defence at a time. Lab 5 turns that into disciplined chaos experiments. Labs 6-7 cover redundancy, gray failure and disaster recovery on real stacks. Labs 8-11 cover change safety (migrations), timeouts and deadlines, idempotency, and a Redis failover. Numbering follows the lesson's day plan (section 20 of `README.md`); this file is authoritative if they ever differ.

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

# Helpers. cfg PORT 'JSON' sets runtime config on an sdm backend (or a tier, see below); stats PORT reads backend stats.
cfg()   { curl -fsS -X POST "http://localhost:$1/__admin/config" -H 'Content-Type: application/json' -d "$2"; echo; }
stats() { curl -fsS "http://localhost:$1/__admin/stats"; echo; }
# Tier helpers (the tier service is defined below): tcfg PORT 'JSON' ; tstats PORT
tcfg()   { curl -fsS -X POST "http://localhost:$1/config" -H 'Content-Type: application/json' -d "$2"; echo; }
tstats() { curl -fsS "http://localhost:$1/stats"; echo; }
# One summary line from a `sdm load http --report json` file: sent ok_2xx dropped achieved_rps p50 p99 p999 max
summ() { jq -r '[.sent,.ok_2xx,.dropped_client,.achieved_rps,.latency_ms.p50,.latency_ms.p99,.latency_ms.p999,.latency_ms.max]|@tsv' "$1"; }
# Success ratio from a json report.
sli()  { jq -r '(.ok_2xx / .sent)' "$1"; }
# Background process bookkeeping so cleanup is one command.
bg()   { "$@" & echo $! >> /tmp/m10.pids; }
cleanup_procs() { [ -f /tmp/m10.pids ] && xargs kill < /tmp/m10.pids 2>/dev/null; rm -f /tmp/m10.pids; }
```

Notes that apply to every lab:

* **Validity checks for every load run.** `dropped_client` is 0, `achieved_rps` is within 2% of the target, and the generator uses well under one core. If a check fails the run says nothing about the server; fix the harness and rerun. `sdm load http` is open-loop, so a slow server produces queueing in the *latency numbers* rather than slowing the offered rate.
* `sdm load http --report json` prints its final report to stdout; `--out FILE` writes per-interval JSON-lines. The field names used here (`.ok_2xx`, `.sent`, `.status_counts`, `.errors`, `.latency_ms.p99`, `.achieved_rps`, `.dropped_client`) are those of `tools/CONTRACT.md`. If your build nests them differently, adapt the `jq` in the helpers once.
* **Backend behaviour caveats to confirm once.** Before lab 1 run `curl -s -w '%{time_total}\n' localhost:9000/` after `cfg 9000 '{"latency_ms":{"dist":"const","mean":50}}'` and confirm `latency_ms` applies to `GET /`. If it only applies to `/work`, use `/work?ms=N` as the downstream path in every lab (set the tier's `DOWNSTREAM_PATH`). Also confirm whether `error_rate` applies to `GET /`.
* Ports: leaf backend 9000; tiers 9001 (A), 9002 (B), 9003 (C); proxy listen 9100, admin 9190; HAProxy stack 8080 (LB), 8404 (stats), backends 9101-9104; Postgres 5432; Redis 6379/6380, Sentinels 26379-26381.
* Seeds: generated data and simulator runs pass explicit `--seed` values (listed per lab). The load generator and backend use real clocks, so for those runs repeat three times and report the spread.
* Data volume guidance is given in the labs where data size matters (7, 8, 10): a **quick path** (about 1M rows, minutes) and a **full path** (20M-100M rows, tens of minutes to hours, 3-15 GB of disk). Do the quick path first; do the full path at least once for lab 7 because restore time is the point.

### 0.1 The `tier` service (you implement it once; labs 1-4, 9 use it; the project reuses its ideas)

Reliability mechanisms live in the caller, so the labs need a small configurable caller. `sdm backend` is a leaf only (it cannot call anything). Implement a service called **tier** in any language, to this behaviour contract. Start it with environment variables `PORT`, `NAME`, `DOWNSTREAM` (a base URL, for example `http://localhost:9000`; empty means "no downstream").

| Endpoint | Behaviour |
|---|---|
| `GET /call` | One logical operation. If `self_error_rate` fires (probability), return 500. Otherwise call `GET {DOWNSTREAM}/` with up to `attempts` attempts under the policies below. 200 `{"ok":true}` if a downstream attempt returned 2xx; 502 if all attempts failed; 503 if rejected locally (shed, bulkhead, breaker open, retry budget exhausted on the first attempt is NOT a rejection); 504 if the deadline was already exhausted on arrival or expired between attempts. With `fallback=true`, a would-be 502/503/504 from the downstream path becomes 200 `{"ok":true,"degraded":true}`. |
| `GET /local` | Local work only: occupy a worker for `local_ms`, return 200. Shares the worker pool with `/call`. |
| `GET /health` | 200 always (process liveness only). |
| `GET /stats` | JSON counters: `inbound, attempts_out, ok, degraded, fail_502, rejected_503, deadline_504, in_flight, in_flight_downstream, breaker_state` (`closed|open|half_open`). `POST /stats/reset` zeroes the counters. |
| `POST /config` | JSON, any subset of the keys below, applied at runtime. The same keys are read from the environment at start (upper-case). |

| Config key | Default | Meaning |
|---|---|---|
| `workers` | 64 | fixed worker pool shared by `/call` and `/local`; a request holds a worker for its entire duration |
| `accept_queue` | 128 | requests waiting for a worker; when full, reply 503 immediately |
| `self_error_rate` | 0 | probability of returning 500 locally before doing anything else |
| `local_ms` | 5 | duration of `/local` |
| `attempts` | 1 | maximum downstream attempts per `/call` (1 = no retries) |
| `timeout_ms` | 1000 | per-attempt timeout (connect plus response) |
| `retry_on` | `["timeout","connect","500","502","503"]` | which outcomes may be retried; others fail at once |
| `backoff` | `"none"` | `none`, `full_jitter` (`uniform(0,min(cap,base*2^n))`), or `decorrelated` |
| `backoff_base_ms`, `backoff_cap_ms` | 50, 2000 | backoff parameters |
| `retry_budget_pct` | 0 (off) | retries may not exceed this percent of first attempts over a sliding 10 s window |
| `max_inflight_downstream` | 0 (off) | bulkhead: at most N concurrent downstream attempts; the (N+1)th is rejected at once with 503 (no queueing) |
| `breaker` | `{"enabled":false}` | `{"enabled":true,"window":20,"min_calls":10,"failure_ratio":0.5,"open_ms":5000}`; timeouts and 5xx count as failures; open rejects with 503 and is not retried |
| `shed_inflight` | 0 (off) | if inbound in-flight exceeds N, reply 503 with `Retry-After: 1` before taking a worker |
| `propagate_deadline` | false | read request header `X-Deadline-Ms` (relative remaining budget); each attempt's timeout becomes `min(timeout_ms, remaining - 10)`; forward the new remainder downstream in the same header; refuse (504) when remaining is at most 10 ms |
| `fallback` | false | see `/call` above |

Conformance checks (run these before using the tier; each is a one-liner you should script):

1. Leaf healthy: `curl -s -o /dev/null -w '%{http_code}\n' localhost:9001/call` prints 200.
2. `cfg 9000 '{"error_rate":1.0}'`, `tcfg 9001 '{"attempts":3}'`, `tstats 9001` shows `attempts_out` rising by exactly 3 per call.
3. `tcfg 9001 '{"retry_on":["timeout"]}'`: the same failing call now raises `attempts_out` by 1 (500 is not retried).
4. `tcfg 9001 '{"propagate_deadline":true}'` and `curl -H 'X-Deadline-Ms: 0' localhost:9001/call` returns 504 and `attempts_out` does not move.
5. With 4 concurrent slow leaf calls and `workers=2, accept_queue=1`, the 4th concurrent request gets 503 quickly.

Start the chain used by labs 1-3 (leaf, then C, B, A, each pointing at the next):

```sh
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":10},"max_concurrent":64,"queue_len":256}'
PORT=9003 NAME=C DOWNSTREAM=http://localhost:9000 bg ./tier
PORT=9002 NAME=B DOWNSTREAM=http://localhost:9003 bg ./tier
PORT=9001 NAME=A DOWNSTREAM=http://localhost:9002 bg ./tier
sdm util wait-http http://localhost:9001/health --timeout 30s
```

(Replace `./tier` with however you start your implementation. Labs say "A", "B", "C" for the tiers and "leaf" for the `sdm backend`.)

---

## Lab 1: Baseline and availability arithmetic

**Goal.** Measure a request-based SLI through a chain of independently failing hard dependencies and check it against the product formula (lesson 3.2); turn one hard dependency into a soft one with a fallback and see the SLI and the "degraded" ratio move as predicted; convert a measured error ratio into a burn rate.

**Prerequisites.** Section 0, the chain A -> B -> leaf (stop C: use `PORT=9002 NAME=B DOWNSTREAM=http://localhost:9000`, A pointing at B). No containers. Expect about 15 minutes of load time.

**Setup.**

```sh
tcfg 9001 '{"self_error_rate":0.01,"attempts":1}'
tcfg 9002 '{"self_error_rate":0.02,"attempts":1}'
cfg  9000 '{"error_rate":0.03}'
```

**Tasks.**

1. *Predict.* Compute the expected end-to-end success ratio `0.99 * 0.98 * 0.97` and the expected failures per 60,000 requests. (Answer for checking afterwards: 0.941094, about 3,534 failures.)
2. *Measure.* Run three times, 5 minutes each:

   ```sh
   sdm load http --url http://localhost:9001/call --rps 200 --duration 305s --warmup 5s \
       --concurrency 256 --timeout 2s --report json > /tmp/l1-run1.json
   summ /tmp/l1-run1.json; sli /tmp/l1-run1.json
   ```
3. *Burn rate.* Take your measured error ratio `e = 1 - sli`. For an SLO of 99.9% compute the burn rate `e / 0.001` and the time to exhaust a 30-day budget at that rate (`720 h / burn`). Then compute the largest hard-dependency count at 99.9% each that still permits a 99.9% composite SLO (answer: one, the service itself; this is why composite SLOs need fallbacks or redundancy).
4. *Soft dependency.* Enable the fallback on A and rerun task 2:

   ```sh
   tcfg 9001 '{"fallback":true}'
   sdm load http --url http://localhost:9001/call --rps 200 --duration 305s --warmup 5s --timeout 2s --report json > /tmp/l1-fb.json
   tstats 9001
   ```
5. *Latency is part of "good".* Define good as `2xx and latency <= 100 ms`. Using `jq` on a run with `--out /tmp/l1-fb.jsonl` (or the report percentiles), state what fraction of requests exceed 100 ms. At a constant 10 ms leaf latency it should be near zero; now set `cfg 9000 '{"latency_ms":{"dist":"lognormal","mean":10,"p99_factor":12}}'` and measure again. The SLI under a latency-inclusive definition is lower than the plain success ratio; record by how much.

**What to measure.** `ok_2xx / sent` (SLI), `status_counts`, tier `degraded` counter, p50/p99/p999, burn rate.

**Expected observations.** Without fallback: SLI 0.941 within about +/- 0.004 (binomial noise on 60,000 requests is about 0.1 percentage points, so +/- 0.004 allows for tail effects). With fallback on A: SLI 0.990 +/- 0.002 (only A's own 1% self-errors remain), and `degraded / inbound` about 0.049 (0.99 * (1 - 0.98 * 0.97) = 0.0489). Burn rate about 59x: the monthly budget is gone in about 12 hours. Latency percentiles are hardware-dependent but p50 should be near 2 x (tier overhead) + 10 ms leaf.

**Break it.** Set `cfg 9000 '{"fail_mode":"hang"}'` for 20 s while load runs with `--timeout 2s` and the tiers' default `timeout_ms=1000`. Observe how long the SLI stays at the fallback ratio, what `tstats 9001` and `tstats 9002` show for `in_flight`, and what happens to A if you also set `timeout_ms` to 60000 (workers are exhausted in about `workers / rps` seconds: 64 / 200 = 0.32 s). Restore with `cfg 9000 '{"fail_mode":"none"}'`.

**Reflection.**

1. Which of your three dependencies contributed most to the unavailability, and what is the cheapest way to remove its contribution?
2. Why does the fallback improve availability to 0.99 and not to 1.0? What would have to change for the SLO to exceed A's own availability?
3. The product formula assumed independence. Name one realistic correlation among A, B and leaf that would make the real number worse.

**Cleanup.** `cleanup_procs` (stops leaf and tiers; restart them for the next lab).

---

## Lab 2: Retry amplification, budgets and jitter

**Goal.** Reproduce the `m^n` load multiplier on the deepest tier, show that the real multiplier at partial failure is `(1 - p^N)/(1 - p)`, and bound it with a retry budget; then show with a synchronized outage how jitter spreads the retry wave.

**Prerequisites.** Section 0; full chain A -> B -> C -> leaf; all tiers `timeout_ms=1000`.

**Setup.**

```sh
for p in 9001 9002 9003; do tcfg $p '{"attempts":3,"backoff":"none","retry_budget_pct":0,"self_error_rate":0,"fallback":false}'; done
cfg 9000 '{"latency_ms":{"dist":"const","mean":10},"error_rate":1.0}'
for p in 9001 9002 9003; do curl -fsS -X POST localhost:$p/stats/reset >/dev/null; done
```

**Tasks.**

1. *Predict.* Three retrying tiers with 3 attempts each. At leaf error probability p = 1.0 the multiplier on the leaf is `3^3 = 27`. For p = 0.5 and p = 0.9 compute `(1 - p^27)/(1 - p)`. (Answers: p = 0.5 gives 2.00; p = 0.9 gives 9.42. The multiplier is only 27 when failure is total.)
2. *Measure at p = 1.0.* Send 1,000 user requests sequentially or at a low rate:

   ```sh
   sdm load http --url http://localhost:9001/call --rps 50 --duration 25s --timeout 5s --report json > /tmp/l2-p100.json
   tstats 9001; tstats 9003
   ```

   Multiplier = `attempts_out` on C divided by `inbound` on A. A's `inbound` is the number of user requests.
3. *Repeat at p = 0.5 and p = 0.9* (`cfg 9000 '{"error_rate":0.5}'`, reset stats between runs). Tabulate predicted versus measured multiplier.
4. *Retry at one layer only.* Set `attempts` to 1 on B and C, keep 3 on A (`tcfg 9002 '{"attempts":1}'` and C likewise). At p = 1.0 the multiplier should be 3. Set also `retry_on` to `["timeout"]` on A and observe that 500s are no longer retried (multiplier 1).
5. *Budget.* Restore 3 attempts on all tiers; set `retry_budget_pct` to 10 on all three and run at p = 1.0 again. The worst-case bound is `1.1^3 = 1.331`.
6. *Jitter.* Set p back to 0 and `attempts` 3, `timeout_ms` 1000, `backoff_base_ms` 100, `backoff_cap_ms` 2000 on A and B and C. Start 300 rps for 40 s. At t = 10 s set `cfg 9000 '{"error_rate":1.0}'` for 3 s then `'{"error_rate":0.0}'`. In a second terminal sample the leaf served counter every 100 ms for the run:

   ```sh
   for i in $(seq 1 400); do stats 9000 | jq -r .served; sleep 0.1; done | awk 'NR>1{print $1-prev}{prev=$1}' > /tmp/l2-deltas.txt
   sdm util histogram /tmp/l2-deltas.txt
   ```

   Do this once with `backoff:none` and once with `full_jitter` on all tiers. Compare the **max** 100 ms delta to the **mean** (peak-to-mean ratio) after the outage ends.

**What to measure.** `attempts_out` (C) / `inbound` (A) multiplier per p; budget-bounded multiplier; peak-to-mean ratio of leaf arrivals per 100 ms after recovery.

**Expected observations.** Multipliers: 27 (p = 1), about 9.4 (p = 0.9), about 2.0 (p = 0.5), each within 5% because the experiment is deterministic enough at 1,000 requests (p = 0.9 and 0.5 are random: expect +/- 5%). One retrying layer: 3. With a 10% budget: 1.2 to 1.35 (initial-window transients can slightly exceed the steady-state bound; the sliding window matters, so state your window). Jitter: with `backoff:none` the retry arrivals after recovery are bunched (peak-to-mean noticeably above 1.5 within the retry horizon); with `full_jitter` the peak-to-mean ratio is lower. The size of the difference is hardware- and parameter-dependent; the sign should not be.

**Break it.** Make the leaf recover only partially: `cfg 9000 '{"error_rate":0.5}'` with offered load 600 rps and `max_concurrent` 8 on the leaf (capacity about 800 rps at 10 ms). Compute the effective offered load at the leaf with the p = 0.5 multiplier 2.0 (1,200 rps, above capacity) and observe the leaf `queue_depth` and `rejected` in `stats 9000` rise: retries have turned a half-broken dependency into an overloaded one. Restore `max_concurrent` to 64.

**Reflection.**

1. At what depth does a 2-attempt policy (one retry) exceed a 10x multiplier at p = 1?
2. Why does the budget bound hold regardless of failure ratio while a fixed attempt count does not?
3. Which tier is the right one to own retries in your chain, and why?

**Cleanup.** `cleanup_procs`.

---

## Lab 3: Metastable failure and the recovery playbook

**Goal.** Reproduce a metastable state: a 10-second spike on a server running below capacity before and after leaves a backlog and retries that keep goodput near zero long after the spike ends. Then compare mitigations: no retries, bounded queue (shedding), and the manual playbook (stop the amplifier, shed at the edge).

**Prerequisites.** Section 0; one tier (call it T on port 9001) pointing straight at the leaf: `PORT=9001 NAME=T DOWNSTREAM=http://localhost:9000`. Leaf capacity is `max_concurrent / mean latency` = 8 / 8 ms = 1,000 req/s.

**Setup.**

```sh
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":8},"max_concurrent":8,"queue_len":100000}'
PORT=9001 NAME=T DOWNSTREAM=http://localhost:9000 bg ./tier
tcfg 9001 '{"workers":2000,"accept_queue":2000,"timeout_ms":1000,"attempts":1}'
# Simulator reference: the same queue without retries (sim time units are seconds).
sdm sim queue --arrival-rate 900 --service-rate 125 --servers 8 --duration 600s --seed 31
```

(The tier needs many workers so that it is not itself the bottleneck: a waiting call costs a worker.)

**Tasks.**

1. *Find the capacity.* Ramp with `--rps-profile "0s:100,60s:1400"` for 60 s against `http://localhost:9001/call` with `--timeout 3s --interval 1s`. Note the rate at which `ok_2xx` per second stops increasing: that is your measured capacity (expected near 1,000).
2. *Predict.* Baseline load 900 rps, a spike of 1,500 rps for about 10 s. Backlog after the spike is about `(1500 - 1000) * 10 = 5,000` requests (5 s of work); drain rate with no retries is `1000 - 900 = 100` per second.
3. *Run A: no retries.* `tcfg 9001 '{"attempts":1}'`. Profile `"0s:900,30s:900,31s:1500,41s:1500,42s:900,200s:900"`, `--duration 200s --interval 1s --timeout 3s --report json --out /tmp/l3-A.jsonl`. Per interval compute goodput (2xx with latency under 1 s; the tier's own timeout is 1 s so 2xx implies under 1 s) and find the **time to recover**: seconds after t = 42 s until goodput returns to at least 95% of 900.
4. *Run B: retries.* Restart the leaf stats (`cfg 9000` as in setup; allow the queue to drain between runs by waiting until `stats 9000` shows `queue_depth` 0). `tcfg 9001 '{"attempts":3,"backoff":"none"}'` and repeat the run. Record goodput over time and whether it recovers within the 200 s window.
5. *Run C: bounded queue plus no retry on overload.* `cfg 9000 '{"queue_len":16}'` (maximum wait about 16 ms) and `tcfg 9001 '{"attempts":3,"retry_on":["timeout","connect","500"]}'` so overload (503) is not retried. Repeat. The leaf sheds instead of queueing; goodput during the spike should stay near capacity.
6. *Run D: the manual playbook.* Go back to the Run B configuration. Start the load in the background, and at t = 70 s (28 s after the spike ended, while goodput is still collapsed) apply the playbook by hand:

   ```sh
   # step 1: stop the amplifier
   tcfg 9001 '{"attempts":1}'
   # step 2: shed load at the edge: this is done by the load profile, which drops to 300 rps from 70 s to 110 s
   ```

   with profile `"0s:900,30s:900,31s:1500,41s:1500,42s:900,70s:900,71s:300,110s:300,111s:900,200s:900"`. Record the time from step 1 until goodput is back to 95% of the offered rate.
7. *Does the backend drop abandoned requests?* While the backlog exists, compare `stats 9000` `served` with the number of 2xx the client counted. If `served` exceeds client-observed successes, the leaf is doing work nobody reads (this is the "wasted" column of the lesson's model). Record the ratio; list it under "Tool requests" if you cannot tell.

**What to measure.** Goodput per second (2xx per interval), p99 latency per interval, leaf `queue_depth` and `served`, time to recover.

**Expected observations.** Run A: goodput collapses during and after the spike and returns to about 900 within about 40 to 80 s of the spike ending (the model gives backlog/drain = 5,000 / 100 = 50 s, minus the time until waits fall under the 1 s timeout; abandoned requests that the leaf still serves can lengthen it). Run B: goodput stays far below offered load (typically under 30%) and does **not** recover inside 200 s, because effective load is above capacity: this is the metastable state. Run C: goodput during the spike stays close to 1,000 and recovers within a few seconds of the spike ending; 503 counts appear in `status_counts`. Run D: recovery within about 5 to 30 s of step 1 plus the quieter period, much faster than waiting. All of these are shapes; exact seconds are hardware-dependent.

**Break it.** In Run C, set `queue_len` back to 100000 but keep the tier's `attempts` at 1 and **raise the client timeout** to 30 s (`--timeout 30s`) and the tier `timeout_ms` to 30000. Observe that latency, not errors, now carries the damage: p99 climbs to many seconds, the SLI as "2xx within 1 s" is the same as before, but the plain success ratio looks healthy. Explain why error-rate alerts alone miss this.

**Reflection.**

1. Which single configuration change in Run C prevented the metastable state: the bounded queue, or not retrying 503? Test each separately to find out.
2. The playbook shed load by the client profile. In production who sheds, and where (the lesson's section 8.3)?
3. Why would adding capacity during the incident possibly not help?

**Cleanup.** `cleanup_procs`.

---

## Lab 4: Cascading failure from a slow dependency, and fixing it one defence at a time

**Goal.** Show that one slow dependency can take down an unrelated endpoint of the same service through a shared worker pool, then apply timeout, bulkhead, breaker, load shedding and fallback in turn, recording the improvement of each. Verify the Little's-law predictions for how many workers are held.

**Prerequisites.** Section 0; `sdm proxy` between B and the leaf.

**Setup.**

```sh
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":256,"queue_len":256}'
bg sdm proxy --listen :9100 --upstream localhost:9000 --admin :9190
PORT=9002 NAME=B DOWNSTREAM=http://localhost:9100 bg ./tier
tcfg 9002 '{"workers":50,"accept_queue":128,"local_ms":5,"timeout_ms":10000,"attempts":1,"backoff":"none"}'
```

Two simultaneous load generators for every step: `/call` at 150 rps and `/local` at 100 rps, each for 60 s (the fault is injected 10 s in, removed at 40 s):

```sh
run_step() {  # run_step NAME
  sdm load http --url http://localhost:9002/call  --rps 150 --duration 60s --timeout 5s --report json > /tmp/l4-$1-call.json &
  sdm load http --url http://localhost:9002/local --rps 100 --duration 60s --timeout 5s --report json > /tmp/l4-$1-local.json &
  sleep 10; curl -fsS -X POST localhost:9190/faults -d '{"latency_ms":3000}'; echo
  sleep 30; curl -fsS -X DELETE localhost:9190/faults; echo
  wait
  echo "--- $1: /call";  summ /tmp/l4-$1-call.json;  jq -c .status_counts /tmp/l4-$1-call.json
  echo "--- $1: /local"; summ /tmp/l4-$1-local.json; jq -c .status_counts /tmp/l4-$1-local.json
  tstats 9002
}
```

**Tasks.**

1. *Check the injected delay.* `curl -fsS -X POST localhost:9190/faults -d '{"latency_ms":1000}'`, then `curl -s -w '%{time_total}\n' localhost:9100/` and decide whether `latency_ms` is applied once or per direction. Adjust the number you inject so that a request is slowed by 3 s in total. Clear with `DELETE /faults`.
2. *Predict worker demand* with Little's law `N = lambda * W` for each step below. Worker pool is 50.

   | Step | Config on B | W held per `/call` during fault | Demand at 150 rps | Prediction for `/local` |
   |---|---|---|---|---|
   | 0 | timeout 10 s | 3 s | 450 workers | starved: 503s and timeouts |
   | 1 | timeout 500 ms | 0.5 s | 75 | still starved: 75 > 50 |
   | 2 | + bulkhead 20 | 0.5 s, at most 20 held | 20 | healthy |
   | 3 | + breaker | about 0 once open | near 0 | healthy |
   | 4 | + shed_inflight 40 | n/a | n/a | healthy, bounded latency under overload |
   | 5 | + fallback | n/a | n/a | `/call` returns degraded 200 |

3. *Run step 0.* `run_step s0`. Record `/local` error ratio, p99 and the tier's `in_flight` peak.
4. *Step 1.* `tcfg 9002 '{"timeout_ms":500}'`; `run_step s1`.
5. *Step 2.* `tcfg 9002 '{"max_inflight_downstream":20}'`; `run_step s2`.
6. *Step 3.* `tcfg 9002 '{"breaker":{"enabled":true,"window":20,"min_calls":10,"failure_ratio":0.5,"open_ms":5000}}'`; `run_step s3`. Sample `tstats 9002 | jq -r .breaker_state` every second during the run and write down the state transitions and when they happened.
7. *Step 4.* `tcfg 9002 '{"shed_inflight":40}'`; `run_step s4`. Then repeat the run with `/call` at 600 rps for 20 s with no fault, to see shedding under pure overload.
8. *Step 5.* `tcfg 9002 '{"fallback":true}'`; `run_step s5`.
9. *Recovery.* After the fault clears at 40 s, find from the `--out` series (add `--out /tmp/l4-sX-call.jsonl --interval 1s` to the `/call` generator) how many seconds until `/call` success is at least 99% again, for steps 1, 3 and 5.

**What to measure.** For each step: `/local` p99 and error ratio, `/call` success ratio and p99, `in_flight` peak, breaker transition times, time to recover.

**Expected observations.** Step 0: `/local` error ratio above 50% during the fault window (the pool is held by `/call` waiters and the accept queue overflows to 503); the unrelated endpoint dies. Step 1: much better than step 0 but `/local` p99 still inflated (demand 75 against 50). Step 2: `/local` p99 returns near its baseline (single-digit milliseconds plus load noise) and `/call` fails fast for most requests (about 150 - 20/0.5 = 110 per second rejected or timed out while the fault is on: roughly 70% of `/call` requests fail). Step 3: after the breaker opens (within about 1 to 2 s at 150 rps with `min_calls=10`) `/call` fails in microseconds; recovery after the fault clears is bounded by `open_ms` (5 s) plus a probe. Step 4: with no fault, 600 rps overload is shed at the tier (503) while accepted requests keep low latency. Step 5: `/call` success ratio near 100% with `degraded` counted. All numbers are hardware-dependent; the order (each step no worse than the previous for `/local`) is the falsifiable claim.

**Break it.** Make the leaf slow *and* the breaker too sensitive: `tcfg 9002 '{"breaker":{"enabled":true,"window":20,"min_calls":2,"failure_ratio":0.5,"open_ms":500}}'` with a 5% random error rate on the leaf (`cfg 9000 '{"error_rate":0.05}'`) at 150 rps. Watch the breaker flap (open, half-open, open) and count how many healthy requests are rejected. This is the "trips on noise" failure of the parameter table in lesson section 7.

**Reflection.**

1. Which step gave the largest improvement for `/local`, and which for `/call`? Why are they different?
2. What did the bulkhead size of 20 cost you in the healthy case? Compute `lambda * W_healthy` (150 * 0.025 s = 3.75) and explain how a bulkhead of 20 relates to it.
3. Why was the breaker's rejection not retried, and what would happen if it was?

**Cleanup.** `cleanup_procs; curl -fsS -X DELETE localhost:9190/faults 2>/dev/null`.

---

## Lab 5: Chaos experiments with a hypothesis log

**Goal.** Run at least five chaos experiments against a real load-balanced stack using the experiment template from lesson section 16.1 (steady state, hypothesis, injection, abort guard, prediction, observation, verdict), and refute at least one of your own hypotheses.

**Prerequisites.** Docker; HAProxy stack. The first start builds the `sdm` image and takes a few minutes.

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
sdm util wait-http http://localhost:8080/ --timeout 60s
for p in 9101 9102 9103 9104; do cfg $p '{"latency_ms":{"dist":"const","mean":10},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'; done
# Capacity per backend about 8 / 10 ms = 800 rps; four backends about 3,200 rps.
# Steady-state control run (record this first, 60 s):
sdm load http --url http://localhost:8080/ --rps 1200 --duration 60s --warmup 5s --timeout 2s --report json > /tmp/l5-control.json
summ /tmp/l5-control.json
```

Write `hypotheses.md` with a table whose columns are exactly: hypothesis, steady-state metric, injection, abort condition, prediction, observation, verdict and action. Fill hypothesis, metric, injection, abort and prediction **before** each run. The steady state is "client success ratio 99.9% or better and p99 under 100 ms at 1,200 rps".

**Experiments.** Run each for 90 s of load at 1,200 rps with the injection starting at 20 s and ending at 60 s. The abort condition for all is: client error ratio over 20% for 10 consecutive seconds, then run the restore command.

| # | Injection | Restore | A prediction to write down |
|---|---|---|---|
| E1 | `docker stop sdm-backend3` | `docker start sdm-backend3` | errors in the first seconds only, fewer than 1% of requests overall (HAProxy `option redispatch` and `retries 2` handle connect failures) |
| E2 | `cfg 9102 '{"latency_ms":{"dist":"const","mean":300}}'` | `cfg 9102 '{"latency_ms":{"dist":"const","mean":10}}'` | p99 rises to about 300 ms for the share of requests sent to backend2 (round-robin: 25%); success ratio stays near 100% because the check path stays healthy |
| E3 | `cfg 9101 '{"fail_mode":"hang"}'` | `cfg 9101 '{"fail_mode":"none"}'` | requests to backend1 hang until the client's 2 s timeout, until HAProxy's checks mark it down (about `fall 3 * inter 2s` = 6 s plus up to one interval); after that errors stop |
| E4 | `cfg 9103 '{"error_rate":0.3}'` (health stays 200) | `cfg 9103 '{"error_rate":0}'` | client error ratio about 7.5% for the whole injection (0.3 * 25%), because active health checks do not see it |
| E5 | your own design, different from E1-E4: for example `docker stop` two backends at 2,000 rps, or `docker pause sdm-backend2`, or set `max_concurrent` to 2 on one backend | yours | yours, with numbers |

For each run capture a report: `sdm load http --url http://localhost:8080/ --rps 1200 --duration 90s --warmup 5s --timeout 2s --interval 1s --report json --out /tmp/l5-E1.jsonl > /tmp/l5-E1.json`, and watch `http://localhost:8404/stats`. Inject from another terminal with `sleep 20; <inject>; sleep 40; <restore>`. Per-second series: `sdm util tail-lat --window 1s < /tmp/l5-E1.jsonl`.

**What to measure.** Per experiment: overall success ratio, per-second error ratio during the injection window, p99 per window, time from injection to first error, time to detection (HAProxy marks server DOWN), time from restore to a clean window.

**Expected observations.** E1: under 1% errors, hypothesis likely holds. E2: holds on success ratio, fails on any latency SLO below 300 ms: if your hypothesis said "p99 stays under 100 ms" it is refuted, which is the instructive result. E3: errors for roughly the detection window then none; if you predicted 0 errors you will be refuted, because a hang is not a connect failure and is not redispatched. E4: the active health checks never fire; the error ratio persists for the whole injection (this is Lab 6's subject). All timings are hardware-dependent.

**Break it.** E6 (mandatory): abort-guard test. Inject something that violates your abort condition (for example E4 at `error_rate` 0.9 on two backends) and verify that your abort command restores steady state within 10 s. Time it. An abort path you never tested is not a safety.

**Reflection.**

1. How many of your predictions held? A calibration below about 70% is normal at first; what did the refuted ones have in common (a missing mechanism, a wrong constant, a wrong assumption about retries)?
2. Which metric would have told you about E4 in production, given that health checks said all was well?
3. Choose one experiment and write the automated version: a shell script with inject, wait, assert (on `jq` of the report), restore. This is the unit of the project.

**Cleanup.** `docker compose -f infra/compose/haproxy.yml down -v`.

---

## Lab 6: Failover, gray failure, and N-1 capacity

**Goal.** (A) Compare detection time and client-visible errors for three ways a backend can fail: crash, hang, and gray (errors with a healthy `/health`). (B) Implement client-side outlier ejection with a cap and compare it to active probing. (C) Verify the N-1 capacity rule: the same failure is harmless at 50% utilization and an outage at 94%.

**Prerequisites.** Docker; the same HAProxy stack as lab 5. A small watcher script (you write it; behaviour specified below).

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
sdm util wait-http http://localhost:8080/ --timeout 60s
for p in 9101 9102 9103 9104; do cfg $p '{"latency_ms":{"dist":"const","mean":10},"max_concurrent":8,"queue_len":16,"error_rate":0,"fail_mode":"none","healthy":true}'; done
```

**Part A: three failure kinds** (load `--rps 800 --duration 60s --timeout 2s --interval 1s`, inject at 15 s, restore at 45 s).

| Failure | Injection on backend1 | Restore |
|---|---|---|
| crash | `docker stop sdm-backend1` | `docker start sdm-backend1` |
| reset | `cfg 9101 '{"fail_mode":"reset"}'` | `cfg 9101 '{"fail_mode":"none"}'` |
| hang | `cfg 9101 '{"fail_mode":"hang"}'` | `cfg 9101 '{"fail_mode":"none"}'` |
| gray | `cfg 9101 '{"error_rate":0.25}'` | `cfg 9101 '{"error_rate":0}'` |

1. Predict for each: errors during the first few seconds, errors afterward, and whether HAProxy ever marks the server DOWN (`curl -s localhost:8404/stats\;csv | awk -F, '$2=="backend1"{print $18}'`; column 18 is `status`).
2. Run each and record the number of failed requests in the injection window and the seconds until errors stop.

**Part B: outlier ejection.** Write `watcher` (any language) to this behaviour. Every 1 s, read the per-server HTTP 5xx and total response counters from HAProxy's Prometheus endpoint `http://localhost:8404/metrics` (look for the series `haproxy_server_http_responses_total` with labels `server` and `code`; confirm names with `curl -s localhost:8404/metrics | grep -i responses_total | head`). Over a sliding 10 s window compute each server's 5xx ratio. If a server's ratio exceeds 10% and at least 50 requests were seen, eject it by `POST`ing `{"healthy":false}` to its admin port (9101-9104, matching the server name) so that the next health check fails. **Never eject more than 1 of 4 servers**, and un-eject (set `healthy:true`) a server after 30 s to probe it again.

3. Run the gray failure again with the watcher on. Measure the time from injection to ejection and the errors in between.
4. Predict and measure the detection delay: watcher interval + window fill time + HAProxy `fall 3 * inter 2s`.

**Part C: N-1 capacity.** Per-backend capacity is about 800 rps (`8 / 10 ms`); four backends about 3,200 rps. Take the simulator's view first: a backend modelled as 8 servers with 10 ms service time.

```sh
sdm sim queue --arrival-rate 500 --service-rate 100 --servers 8 --duration 300s --seed 61   # 4 backends at 2,000 rps: rho 0.625
sdm sim queue --arrival-rate 667 --service-rate 100 --servers 8 --duration 300s --seed 61   # 3 backends at 2,000 rps: rho 0.83
sdm sim queue --arrival-rate 750 --service-rate 100 --servers 8 --duration 300s --seed 61   # 4 backends at 3,000 rps: rho 0.94
sdm sim queue --arrival-rate 1000 --service-rate 100 --servers 8 --duration 300s --seed 61  # 3 backends at 3,000 rps: rho 1.25
```

5. Run the real stack at 2,000 rps and then at 3,000 rps for 60 s each, stopping `sdm-backend4` at 20 s. Compare p99 and success ratio before and after the loss to the simulator's trend.

**What to measure.** Errors in window, time to stop erroring, HAProxy server status, ejection time, p99 and success ratio before and after the loss at two utilizations.

**Expected observations.** Crash: few errors (refused connections are redispatched), HAProxy marks DOWN after about 6 s. Reset: similar, but in-flight requests fail. Hang: requests to backend1 time out at the client's 2 s until the health check (which also hangs, so it fails after its timeout) removes it: errors for roughly 6 to 10 s, then none. Gray: HAProxy never marks it down; 25% of 25% = about 6.25% error ratio persists until you restore. With the watcher: errors stop roughly 8 to 15 s after injection. Simulator (M/M/8 with exponential service, so pessimistic for the constant 10 ms of the real backend): p99 queueing wait about 10 ms at rho 0.63, about 30 ms at rho 0.84, about 86 ms at rho 0.94, and the 3-backend, 3,000 rps case is rho 1.25: the queue grows without bound (wait in the tens of seconds by the end of a 300 s run). In the real stack at 3,000 rps with one backend gone, expect a large fraction of 503s from backend admission control (`queue_len` 16 overflow) and the client error ratio near the overload fraction `1 - 2400/3000 = 20%`. Hardware-dependent.

**Break it.** Make *all four* backends gray (`error_rate` 0.25 on each) with the watcher running. A naive watcher ejects everything. Show that your cap keeps at least three servers in rotation and explain why ejecting is wrong when the cause is shared (a bad dependency, a bad deploy). This is the panic-threshold argument of lesson section 7.

**Reflection.**

1. Which failure kind had the longest time to heal and why?
2. The watcher uses data the load balancer already has. Why is passive observation more sensitive to gray failure than an active probe of `/health`?
3. If your fleet runs at 80% utilization with 4 nodes, what is the maximum number of simultaneous failures it can tolerate? What utilization would let it tolerate two?

**Cleanup.** `docker compose -f infra/compose/haproxy.yml down -v; kill` the watcher.

---

## Lab 7: Backup, point-in-time recovery, and a measured RTO and RPO

**Goal.** Take a physical base backup and a WAL archive of a Postgres database, destroy data with a logical error (an unqualified `DELETE`), restore to a moment before the mistake in a separate instance, verify with a checksum, and measure the restore time (RTO) and the potential data loss (RPO). Extrapolate to a 2 TB database.

**Prerequisites.** Docker. Disk: quick path (1M rows) about 0.5 GB total; full path (20M rows) about 8 GB; extended (100M rows) about 40 GB. Port 5432 free.

**Setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1"
mkdir -p /tmp/m10-l7

# Enable WAL archiving (restart required).
$PSQL -c "ALTER SYSTEM SET archive_mode = 'on';"
$PSQL -c "ALTER SYSTEM SET archive_command = 'test ! -f /archive/%f && cp %p /archive/%f';"
docker compose -f infra/compose/postgres.yml exec -T -u root postgres sh -c 'mkdir -p /archive /backup && chown postgres:postgres /archive /backup'
docker compose -f infra/compose/postgres.yml restart postgres
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done

$PSQL <<'SQL'
CREATE TABLE orders (
  id          bigint PRIMARY KEY,
  user_id     bigint      NOT NULL,
  status      text        NOT NULL,
  total_cents bigint      NOT NULL,
  currency    char(3)     NOT NULL,
  created_at  timestamptz NOT NULL
);
SQL

# Data: quick path N=1m (seed 71); full path 20m; extended 100m.
N=1m
sdm gen orders --count $N --seed 71 --users 100000 --user-skew zipf:1.1 --format csv --no-header --out /tmp/m10-l7/orders.csv
time $PSQL -c "\copy orders FROM STDIN WITH (FORMAT csv)" < /tmp/m10-l7/orders.csv
$PSQL -c "ANALYZE orders;" -c "SELECT count(*), sum(total_cents) FROM orders;" -c "SELECT pg_size_pretty(pg_total_relation_size('orders'));"
```

**Tasks.**

1. *Base backup.* Time it and compute throughput:

   ```sh
   time docker compose -f infra/compose/postgres.yml exec -T -u postgres postgres \
        pg_basebackup -U app -D /backup/base -Fp -X fetch -c fast -P
   docker compose -f infra/compose/postgres.yml exec -T postgres du -sm /backup/base
   ```

   Throughput (MB/s) = size in MB divided by seconds.
2. *Keep writing after the backup* so WAL accrues. Insert 50,000 more rows with ids above the generated range and update a status column, recording the checksum of the table afterward:

   ```sh
   $PSQL -c "INSERT INTO orders SELECT g, (g % 1000) + 1, 'paid', 1000 + g % 5000, 'USD', now() FROM generate_series(10000001, 10050000) AS g;"
   $PSQL -c "UPDATE orders SET status = 'shipped' WHERE id % 10 = 0;"
   $PSQL -At -c "\copy (SELECT * FROM orders ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/m10-l7/before.csv
   sdm util checksum /tmp/m10-l7/before.csv
   $PSQL -At -c "SELECT count(*), sum(total_cents) FROM orders;"
   ```
3. *Record the target time, then do the damage.* Keep the fractional seconds in the target: truncating to whole seconds puts the target *before* your last committed transactions and silently loses them.

   ```sh
   T=$($PSQL -At -c "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US') || '+00';")
   echo "$T" | tee /tmp/m10-l7/target-time.txt
   sleep 2
   $PSQL -c "DELETE FROM orders WHERE status = 'paid';"     # the mistake: no further predicate
   $PSQL -At -c "SELECT count(*) FROM orders;"
   $PSQL -c "SELECT pg_switch_wal();"                        # force the segment containing the delete into the archive
   sleep 3
   docker compose -f infra/compose/postgres.yml exec -T postgres ls /archive | tail -3
   ```
4. *Predict the RPO question.* If the mistake had not been noticed and the instance had been lost at the moment of the delete **without** a `pg_switch_wal()`, which committed transactions would not exist in the archive? (Everything in the current, unarchived 16 MB segment: with `archive_timeout` unset, that is potentially minutes or hours of writes at low rates. State your measured write rate in bytes of WAL per second and the resulting worst-case RPO of a full segment: `16 MB / rate`.) Measure the WAL rate: `$PSQL -At -c "SELECT pg_current_wal_lsn();"` twice, 60 s apart with the load of step 2's kind running, then `SELECT pg_wal_lsn_diff(b, a)`.
5. *Restore into a separate instance (timed).*

   ```sh
   START=$(date +%s)
   rm -rf /tmp/m10-l7/work && mkdir -p /tmp/m10-l7/work
   docker cp sdm-postgres:/backup/base /tmp/m10-l7/work/base
   docker cp sdm-postgres:/archive /tmp/m10-l7/work/archive
   docker volume create m10-pitr >/dev/null
   docker run --rm -v m10-pitr:/data -v /tmp/m10-l7/work:/work postgres:16 sh -c \
     "cp -a /work/base/. /data/ && chmod 700 /data && chown -R postgres:postgres /data"
   docker run --rm -v m10-pitr:/data postgres:16 sh -c "cat >> /data/postgresql.auto.conf <<EOF
   restore_command = 'cp /archive/%f %p'
   recovery_target_time = '$(cat /tmp/m10-l7/target-time.txt)'
   recovery_target_action = 'promote'
   archive_mode = 'off'
   EOF
   touch /data/recovery.signal; chown postgres:postgres /data/postgresql.auto.conf /data/recovery.signal"
   docker run -d --name m10-pitr -v m10-pitr:/var/lib/postgresql/data -v /tmp/m10-l7/work/archive:/archive:ro -p 5440:5432 postgres:16 postgres
   until docker exec m10-pitr psql -U app -d app -At -c "SELECT NOT pg_is_in_recovery();" 2>/dev/null | grep -q t; do sleep 1; done
   echo "RTO seconds: $(( $(date +%s) - START ))"
   ```

   Note: the restored cluster keeps the roles and database from the backup, so `-U app -d app` works over the local socket. If `postgresql.auto.conf` already has `archive_command` lines from the source, they are ignored with `archive_mode = 'off'`.
6. *Verify.*

   ```sh
   docker exec m10-pitr psql -U app -d app -At -c "SELECT count(*), sum(total_cents) FROM orders;"
   docker exec m10-pitr psql -U app -d app -At -c "\copy (SELECT * FROM orders ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/m10-l7/after.csv
   sdm util checksum /tmp/m10-l7/before.csv ; sdm util checksum /tmp/m10-l7/after.csv
   ```

   The two checksums must be equal.
7. *Extrapolate.* From your measured base backup throughput `X` MB/s compute the restore time for 2 TB (2,000,000 MB): `2,000,000 / X` seconds. For X = 100 that is 20,000 s (5.6 h) before WAL replay and warm-up. Write the RTO you would promise for a database of that size and what you would change (parallel restore, snapshots, standby promotion) to meet a 1 hour RTO.

**What to measure.** Base backup seconds and MB/s; rows and size; WAL bytes per second; restore wall-clock (RTO) split into file copy, recovery replay and startup; checksum equality; RPO with and without `pg_switch_wal()`.

**Expected observations.** Checksums equal; `count(*)` after restore equals the pre-delete count. Base backup throughput is hardware-dependent (a laptop SSD in Docker Desktop commonly gives 100 to 400 MB/s; the quick path finishes in seconds). Restore time for the quick path is on the order of 10 to 60 s, dominated by file copies and the WAL replay of 50,000 inserts plus a 100,000-row update. For the full path the base backup and copy phase scale roughly linearly with size.

**Break it.** Remove a WAL segment from the middle of the archive copy (`ls /tmp/m10-l7/work/archive`, delete one file older than the target segment but newer than the base backup's start), repeat step 5 with a fresh volume (`docker rm -f m10-pitr; docker volume rm m10-pitr`), and observe how recovery fails or stops early (expect a log message that recovery ended before reaching the target, or a missing-file error; read `docker logs m10-pitr`). Conclude: what monitoring would have detected the gap before the day you needed the archive? (The age of the newest restorable point, and a restore drill.)

**Reflection.**

1. Why did replication not protect you from the `DELETE`? What would a replica have shown?
2. Which part of your RTO scaled with data size and which did not?
3. What would you automate so that a restore drill runs weekly without a human?

**Cleanup.**

```sh
docker rm -f m10-pitr; docker volume rm m10-pitr
docker compose -f infra/compose/postgres.yml down -v
rm -rf /tmp/m10-l7
```

---

## Lab 8: Schema migrations under load (expand, migrate, contract)

**Goal.** Show that a naive DDL can stall every writer by queueing behind one long transaction, bound the damage with `lock_timeout`, and then perform a rename-style migration with expand, backfill, switch and contract while a steady write workload runs with no failed transactions.

**Prerequisites.** Docker; Postgres stack. Table sizes: quick path 1M rows; full path 20M rows (the index build and validation times scale with it).

**Setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1"
$PSQL <<'SQL'
CREATE TABLE orders (
  id bigint PRIMARY KEY, user_id bigint NOT NULL, status text NOT NULL,
  total_cents bigint NOT NULL, currency char(3) NOT NULL, created_at timestamptz NOT NULL
);
SQL
N=1m   # full path: 20m
sdm gen orders --count $N --seed 81 --users 100000 --format csv --no-header --out /tmp/l8-orders.csv
$PSQL -c "\copy orders FROM STDIN WITH (FORMAT csv)" < /tmp/l8-orders.csv
$PSQL -c "ANALYZE orders;"

# Steady write workload: pgbench custom script, rate limited, 1 s progress.
docker compose -f infra/compose/postgres.yml exec -T postgres sh -c 'cat > /tmp/w.sql' <<'EOF'
\set id random(1, 1000000)
\set amt random(100, 100000)
UPDATE orders SET status = 'paid', total_cents = :amt WHERE id = :id;
EOF
```

Workload command (run in terminal 2 for each experiment; `-R 300` is 300 transactions per second):

```sh
docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -U app -d app -n -f /tmp/w.sql -c 8 -j 2 -R 300 -T 90 -P 1 -r 2>&1 | tee /tmp/l8-run.txt
```

**Tasks.**

1. *Baseline.* Run the workload alone. Record steady tps (about 300) and mean latency (a few ms).
2. *The queue-behind-a-lock stall.* In terminal 3 open a long transaction that holds a read lock, then try a DDL, while the workload runs:

   ```sh
   # terminal 3: a forgotten analytics transaction
   $PSQL -c "BEGIN; SELECT count(*) FROM orders; SELECT pg_sleep(40); COMMIT;"
   # terminal 4, 10 s after the workload started:
   $PSQL -c "ALTER TABLE orders ADD COLUMN channel text;"
   ```

   Predict: `ALTER TABLE` needs an ACCESS EXCLUSIVE lock, so it waits for the long transaction; every later write queues behind the waiting DDL. Observe `pgbench -P 1` lines: tps drops to 0 and latency spikes for about 30 s. Confirm the blocking chain in another session:

   ```sh
   $PSQL -c "SELECT pid, wait_event_type, wait_event, state, left(query, 50) AS q FROM pg_stat_activity WHERE datname = 'app' AND state <> 'idle' ORDER BY query_start;"
   $PSQL -c "SELECT locktype, mode, granted, pid FROM pg_locks WHERE relation = 'orders'::regclass ORDER BY granted, pid;"
   ```
3. *Bound it with `lock_timeout`.* Drop the column (`ALTER TABLE orders DROP COLUMN channel;` once the stall ends), repeat step 2 with the DDL run as

   ```sh
   $PSQL -c "SET lock_timeout = '2s'; ALTER TABLE orders ADD COLUMN channel text;"
   ```

   The DDL fails after 2 s with a lock timeout error; the write stall is bounded to about 2 s. Write the retry loop (shell) that retries the DDL until it succeeds, with a pause between attempts.
4. *Index builds.* Compare `CREATE INDEX orders_user_idx ON orders (user_id);` (blocks writes for the whole build) with `CREATE INDEX CONCURRENTLY orders_user_idx2 ON orders (user_id);` while the workload runs. Time both and record the write stall of the first (its duration is hardware- and size-dependent; at 1M rows it is on the order of a second or two, at 20M about 20 to 60 s).
5. *Expand and contract a rename.* Goal: `total_cents` becomes `amount_minor`, without downtime. Old application writes `total_cents`; new application writes `amount_minor`. Do the steps, each with the workload running:

   ```sh
   # EXPAND (compatible with the old app): nullable column, trigger to dual-write from the old column.
   $PSQL <<'SQL'
   SET lock_timeout = '2s';
   ALTER TABLE orders ADD COLUMN amount_minor bigint;
   CREATE FUNCTION orders_sync_amount() RETURNS trigger LANGUAGE plpgsql AS $$
   BEGIN
     NEW.amount_minor := NEW.total_cents;
     RETURN NEW;
   END $$;
   CREATE TRIGGER orders_sync_amount_trg BEFORE INSERT OR UPDATE OF total_cents ON orders
     FOR EACH ROW EXECUTE FUNCTION orders_sync_amount();
   SQL
   ```

   ```sh
   # BACKFILL in throttled batches (a shell loop; stop when 0 rows updated; observe latency of the workload and WAL):
   while :; do
     n=$($PSQL -qAt -c "WITH b AS (SELECT id FROM orders WHERE amount_minor IS NULL LIMIT 10000 FOR UPDATE SKIP LOCKED) UPDATE orders o SET amount_minor = o.total_cents FROM b WHERE o.id = b.id RETURNING 1;" | wc -l)
     [ "$n" -eq 0 ] && break; sleep 0.2
   done
   ```

   ```sh
   # VALIDATE without a long write lock:
   $PSQL -c "ALTER TABLE orders ADD CONSTRAINT amount_minor_nn CHECK (amount_minor IS NOT NULL) NOT VALID;"
   $PSQL -c "ALTER TABLE orders VALIDATE CONSTRAINT amount_minor_nn;"
   $PSQL -c "SELECT count(*) FILTER (WHERE amount_minor IS DISTINCT FROM total_cents) AS mismatches FROM orders;"   # must be 0
   ```

   Then "deploy the new app" (switch the workload script to read and write `amount_minor`, with the trigger reversed or both columns written; the point is that both app versions are valid during the rollout) and finally **CONTRACT** after the rollback window:

   ```sh
   $PSQL -c "SET lock_timeout='2s'; DROP TRIGGER orders_sync_amount_trg ON orders; ALTER TABLE orders DROP COLUMN total_cents;"
   ```

   Document precisely at which step a rollback of the application is still possible, and at which it is not.
6. *Verify no failed transactions.* The pgbench summary at the end of each run reports `number of failed transactions` (and with `-r`, per-statement latencies); it must be 0 for the whole expand/backfill/validate sequence.

**What to measure.** Write latency and tps per second (`-P 1` output), the stall duration of step 2 (about the remaining length of the long transaction, up to 40 s) versus step 3 (about 2 s), index build time and stall (plain vs concurrent), backfill throughput (rows per second) and the workload's p99 during backfill.

**Expected observations.** Step 2: tps reads 0 and latency climbs by tens of seconds; the `pg_locks` query shows one ungranted ACCESS EXCLUSIVE request and many ungranted row-level requests behind it. Step 3: the stall is bounded by `lock_timeout` plus normal queueing. Step 4: plain `CREATE INDEX` stalls updates for the build duration; `CONCURRENTLY` takes about two to three times as long but writers continue. Step 5: no stall beyond a few milliseconds from each short DDL; backfill slows writers modestly depending on batch size. Everything timing-related is hardware-dependent.

**Break it.** Skip the throttle: run the backfill as a single unbatched `UPDATE orders SET amount_minor = total_cents;` while the workload runs. Observe WAL volume (`SELECT pg_current_wal_lsn()` before and after, `pg_wal_lsn_diff`), latency, and row-lock waits; and note that rolling it back after a failure would be as expensive again.

**Reflection.**

1. Why did one idle-looking read transaction block *writes* that touch different rows?
2. What does `NOT VALID` followed by `VALIDATE CONSTRAINT` buy, in lock terms?
3. Where in the sequence would a feature flag be the right control for the switch, and what is the abort condition?

**Cleanup.** `docker compose -f infra/compose/postgres.yml down -v; rm -f /tmp/l8-orders.csv`.

---

## Lab 9: Timeouts, tail latency and deadline propagation

**Goal.** (A) Choose a per-attempt timeout from the *measured* healthy latency distribution and measure the false-timeout rate for several settings. (B) Show orphaned work without deadline propagation, and its removal with propagation.

**Prerequisites.** Section 0; chain B -> leaf only (tier B on 9002 pointing at leaf 9000), plus tier A on 9001 pointing at B for Part B.

**Setup.**

```sh
bg sdm backend --port 9000 --name leaf
cfg 9000 '{"latency_ms":{"dist":"lognormal","mean":20,"p99_factor":8},"max_concurrent":256,"queue_len":256}'
PORT=9002 NAME=B DOWNSTREAM=http://localhost:9000 bg ./tier
PORT=9001 NAME=A DOWNSTREAM=http://localhost:9002 bg ./tier
tcfg 9002 '{"attempts":1,"workers":512,"accept_queue":512}'
tcfg 9001 '{"attempts":1,"workers":512,"accept_queue":512,"timeout_ms":10000}'
```

**Tasks (Part A).**

1. *Measure the healthy leaf distribution* directly:

   ```sh
   sdm load http --url http://localhost:9000/ --rps 200 --duration 60s --warmup 5s --timeout 5s --report json > /tmp/l9-leaf.json
   jq '.latency_ms' /tmp/l9-leaf.json
   ```

   Record p50, p99, p999 (the lognormal setting gives a heavy tail; the mean is 20 ms and p99 about 8x the mean in the configuration, check what you actually got).
2. *Predict* the fraction of requests that time out for per-attempt timeouts equal to p50, p99, p999 and 2 x p999 (answers: about 50%, 1%, 0.1%, near 0).
3. *Sweep.* For each timeout `T`: `tcfg 9002 '{"timeout_ms":T}'`, reset stats, run 200 rps for 60 s against `http://localhost:9002/call`, and compute `fail_502 / inbound` from `tstats 9002`.
4. *Pick.* Choose the smallest `T` for which the false-timeout rate is under 0.1% and state the extra tail you pay (a timeout that long holds a worker for `T`).

**Tasks (Part B: deadlines).**

5. *Orphans.* Slow the leaf: `cfg 9000 '{"latency_ms":{"dist":"const","mean":2000}}'`. Client sends 50 rps for 20 s with a 300 ms budget (`--timeout 300ms`, header `X-Deadline-Ms: 300`) at A, with no propagation (`propagate_deadline:false`, A's `timeout_ms` 10000, B's 10000). After the load ends, sample until the system is quiet:

   ```sh
   for i in $(seq 1 30); do echo "$(date +%s) A=$(tstats 9001 | jq .in_flight) B=$(tstats 9002 | jq .in_flight) leaf=$(stats 9000 | jq .in_flight)"; sleep 1; done
   ```

   Compute orphaned work: all requests the client had already abandoned continue to occupy A, B and the leaf for up to 2 s each; the drain time after the load ends is about 2 s, the peak in-flight about `50 * 2 = 100` per tier (Little).
6. *Propagation.* `tcfg 9001 '{"propagate_deadline":true,"timeout_ms":10000}'` and the same on B. Repeat. Each tier now gives up at about 290 ms and B's call to the leaf is abandoned at about 280 ms. Peak in-flight per tier is about `50 * 0.3 = 15`. The leaf still finishes its 2 s sleeps (it cannot abort), so the leaf's in-flight remains near 100 unless you also reduce its latency; record the leaf separately and say why.
7. *Refuse to start.* `curl -s -o /dev/null -w '%{http_code}\n' -H 'X-Deadline-Ms: 5' localhost:9001/call` must return 504 and `attempts_out` on A and B must not move.

**What to measure.** Healthy percentiles; false-timeout rate per `T`; peak and drain time of `in_flight` per tier, with and without propagation; 504 counts.

**Expected observations.** Part A: measured false-timeout rates track the tail mass above `T` within about a factor of two (small-count noise at 0.1%: use at least 12,000 requests). Part B: without propagation peak in-flight per tier is near 100 and the drain takes about 2 s after the client leaves; with propagation per-tier in-flight is near 15 and zero drain time; the leaf's in-flight is unchanged. Hardware-dependent in absolute terms; ratios of about 6x are the claim.

**Break it.** Make A's `timeout_ms` shorter than B's legitimate worst case: set B's leaf latency to 400 ms const and A's `timeout_ms` to 300 with `attempts` 3 (B and leaf unchanged). A abandons work B would have completed and retries into B: measure B's `inbound / A inbound` multiplier (about 3). This is the "inner timeout must exceed what the callee can legitimately take" rule from lesson 5.2.

**Reflection.**

1. Why is a relative remaining budget on the wire better than an absolute timestamp?
2. At 99.9% availability per attempt, what does a per-attempt timeout at p99.9 cost you in SLO terms?
3. What does the leaf need so that deadline propagation also stops *its* work?

**Cleanup.** `cleanup_procs`.

---

## Lab 10: Idempotency under retries and duplicate delivery

**Goal.** Build the idempotent `POST /payments` of lesson section 11 on Postgres, then prove with SQL invariants that retries across crashes and connection drops never double-charge, including under 500 concurrent duplicates of one key.

**Prerequisites.** Docker; Postgres stack; `sdm proxy` for fault injection. Data: quick path 100k accounts; full path 5M accounts (`sdm gen users --count 5m --seed 101`; the id column becomes `accounts.id`).

**Setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1"
$PSQL <<'SQL'
CREATE TABLE accounts (id bigint PRIMARY KEY, balance_cents bigint NOT NULL CHECK (balance_cents >= 0));
CREATE TABLE payments (
  id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  account_id      bigint NOT NULL REFERENCES accounts(id),
  amount_cents    bigint NOT NULL CHECK (amount_cents > 0),
  idempotency_key text,
  created_at      timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE idempotency (
  key         text PRIMARY KEY,
  fingerprint bytea NOT NULL,
  state       text NOT NULL CHECK (state IN ('in_progress','done')),
  response    jsonb,
  created_at  timestamptz NOT NULL DEFAULT now()
);
SQL
sdm gen users --count 100k --seed 101 --format csv --no-header --out /tmp/l10-users.csv
cut -d, -f1 /tmp/l10-users.csv | awk '{print $1",1000000"}' | $PSQL -c "\copy accounts FROM STDIN WITH (FORMAT csv)"
bg sdm proxy --listen :9100 --upstream localhost:9200 --admin :9190    # you will point it at your service (step 4)
```

**Service behaviour you implement (any language).** `POST /payments` with JSON body `{"account_id": 17, "amount_cents": 500}` and header `Idempotency-Key: <string>`:

| Situation | Response | DB effect |
|---|---|---|
| New key | 201 `{"payment_id": N, "balance_cents": B}` | one `payments` row, balance decremented once, `idempotency` row `done`, all in **one** transaction |
| Same key, same body, already done | 200 with the stored response body (same payment_id) | none |
| Same key, same body, still in progress | 409 `{"error":"in_progress"}` with `Retry-After: 1` | none |
| Same key, different body | 422 | none |
| Missing header | 400 | none |
| Insufficient funds | 402, and the idempotency row records `done` with this response | none |

The service listens on 9200 (the proxy forwards 9100 to it).

**Tasks.**

1. *Naive first.* Temporarily implement `POST /payments` ignoring the key (one insert plus a balance update per request). Run 2,000 logical payments through the faulty path: start the drop fault `curl -fsS -X POST localhost:9190/faults -d '{"drop_rate":0.3}'`, and drive with a retrying client:

   ```sh
   seq 1 2000 | xargs -P 8 -I{} curl -s -o /dev/null --retry 6 --retry-all-errors --retry-delay 0 \
     -X POST localhost:9100/payments -H 'Content-Type: application/json' \
     -H 'Idempotency-Key: naive-{}' -d '{"account_id": '"{}"', "amount_cents": 500}'
   ```

   Count duplicates: `SELECT count(*) FROM (SELECT account_id FROM payments GROUP BY account_id HAVING count(*) > 1) d;`. Predict it is greater than zero (a connection drop after the commit but before the response causes a retry that charges again).
2. *Invariants.* Define and save four SQL checks:

   ```sql
   -- I1: at most one payment per idempotency key
   SELECT idempotency_key, count(*) FROM payments WHERE idempotency_key IS NOT NULL GROUP BY 1 HAVING count(*) > 1;
   -- I2: ledger equals balance: for accounts touched, initial 1,000,000 - sum(payments) = balance
   SELECT a.id FROM accounts a JOIN (SELECT account_id, sum(amount_cents) s FROM payments GROUP BY 1) p ON p.account_id = a.id
    WHERE a.balance_cents <> 1000000 - p.s;
   -- I3: every payment has a done idempotency row
   SELECT p.id FROM payments p LEFT JOIN idempotency i ON i.key = p.idempotency_key WHERE p.idempotency_key IS NOT NULL AND i.state IS DISTINCT FROM 'done';
   -- I4: no done row without its payment (atomicity), for 2xx responses
   SELECT i.key FROM idempotency i LEFT JOIN payments p ON p.idempotency_key = i.key WHERE i.state = 'done' AND (i.response->>'status')::int IN (200,201) AND p.id IS NULL;
   ```

   (The service stores `{"status": 201, ...}` in `response`; adapt the `status` key to your schema.) Each must return zero rows. Reset the data between naive and idempotent runs (`TRUNCATE payments, idempotency; UPDATE accounts SET balance_cents = 1000000;`).
3. *Idempotent implementation.* Implement the table above. Repeat step 1 with `Idempotency-Key: k-{}` and re-check I1 to I4: all zero rows. Count requests that took more than one attempt (`xargs` with `curl -w '%{num_retries}'` can log it).
4. *Concurrent duplicates of one key.* Save `body.json` as `{"account_id": 1, "amount_cents": 500}`. Clear the fault (`curl -fsS -X DELETE localhost:9190/faults`) and fire 500 rps of the *same* key for 10 s straight at the service (port 9200):

   ```sh
   sdm load http --url http://localhost:9200/payments --method POST --body-file body.json \
     --header 'Content-Type: application/json' --header 'Idempotency-Key: lab10-fixed-1' \
     --rps 500 --duration 10s --timeout 2s --report json | jq '.status_counts, .errors'
   $PSQL -At -c "SELECT count(*), sum(amount_cents) FROM payments WHERE idempotency_key = 'lab10-fixed-1';"
   ```
5. *Key reuse.* Send the same key with `{"account_id": 1, "amount_cents": 501}`: expect 422 and no new row.
6. *Insufficient funds is a stored outcome.* Set `balance_cents` of account 2 to 100, send 500 with a new key twice: 402 both times, the second a replay of the first.

**What to measure.** Duplicate count (naive vs idempotent), the four invariants, status counts of step 4, p99 latency of the replay path versus the first-time path.

**Expected observations.** Naive: a nonzero duplicate count (roughly a few percent of 2,000 at 30% drop; depends on how many connections die after commit and how the client retries). Idempotent: zero rows from every invariant. Step 4: `status_counts` shows exactly one 201 and the rest 200 and 409; `count = 1` and `sum = 500`; zero 5xx. Latency of replays is lower than the first request.

**Break it.** Remove the unique constraint on `idempotency.key` (or implement check-then-insert in two statements without a constraint) and rerun step 4. Observe more than one payment for the key (a race between the check and the insert). Restore the constraint. Then crash the service between commit and response (kill it with `kill -9` under load, or use the proxy `after_bytes_close` fault) and show the replay path returns the stored result.

**Reflection.**

1. The database transaction made the effect and the key atomic. What changes when the effect is an HTTP call to an external payment provider that you cannot roll back? (Pass the key downstream; use an outbox.)
2. How long must you keep idempotency rows, and what job deletes them?
3. Why is 409 in-progress better than blocking on the row lock for the duplicate?

**Cleanup.** `cleanup_procs; docker compose -f infra/compose/postgres.yml down -v; rm -f /tmp/l10-users.csv`.

---

## Lab 11: Redis Sentinel failover and acknowledged-write loss

**Goal.** Measure how long a Sentinel-managed Redis failover takes from the client's point of view, and how many *acknowledged* writes are lost with asynchronous replication; then bound the loss with `WAIT` and `min-replicas-to-write`, and see what each costs.

**Prerequisites.** Docker; Redis stack (primary, replica, three Sentinels, `down-after-milliseconds` 5000 and `failover-timeout` 15000 per `infra/compose/redis.yml`).

**Setup.**

```sh
docker compose -f infra/compose/redis.yml up -d
sleep 10
docker compose -f infra/compose/redis.yml exec -T sentinel1 redis-cli -p 26379 sentinel get-master-addr-by-name mymaster   # expect: redis / 6379
docker compose -f infra/compose/redis.yml exec -T redis redis-cli info replication | head -8
```

**Tasks.**

1. *Writer.* Run this inside the `sentinel1` container (it resolves the master by asking Sentinel on every write, so it follows the failover; it logs each acknowledged `INCR`):

   ```sh
   cat > /tmp/l11-writer.sh <<'EOF'
   #!/bin/sh
   # usage: l11-writer.sh SECONDS [wait]   (logs: epoch_seconds counter_value for every ACKNOWLEDGED write)
   end=$(( $(date +%s) + $1 )); : > /tmp/l11-acked.log
   while [ "$(date +%s)" -lt "$end" ]; do
     m=$(redis-cli -p 26379 sentinel get-master-addr-by-name mymaster | head -1)
     if [ -z "$m" ]; then sleep 0.1; continue; fi
     if [ "$2" = "wait" ]; then
       out=$(printf 'INCR counter\nWAIT 1 100\n' | timeout 2 redis-cli -h "$m" -p 6379 2>/dev/null)
       v=$(echo "$out" | sed -n 1p); w=$(echo "$out" | sed -n 2p)
       if [ -n "$v" ] && [ "${w:-0}" -ge 1 ] 2>/dev/null; then echo "$(date +%s.%N) $v" >> /tmp/l11-acked.log; fi
     else
       v=$(timeout 2 redis-cli -h "$m" -p 6379 incr counter 2>/dev/null)
       if [ -n "$v" ]; then echo "$(date +%s.%N) $v" >> /tmp/l11-acked.log; fi
     fi
   done
   EOF
   docker compose -f infra/compose/redis.yml cp /tmp/l11-writer.sh sentinel1:/tmp/l11-writer.sh
   ```

   Run the plain variant with `sh /tmp/l11-writer.sh 60` and the `WAIT` variant (step 6) with `sh /tmp/l11-writer.sh 60 wait`. A write counts as acknowledged in the `wait` variant only if `WAIT 1 100` returned at least 1. A shell loop does one process spawn per write, so expect only a few hundred writes per second; run several writers in parallel (using different counter keys is fine for the outage window, but use one shared key if you want the loss count to be exact) to raise the rate.
2. *Predict.* After `docker compose stop redis`: Sentinel marks the primary subjectively down after 5 s, needs 2 of 3 Sentinels to agree, elects a leader, promotes the replica. Client-visible write unavailability is therefore about 5 s plus election and promotion time (a few seconds). The number of acknowledged writes missing from the new primary is whatever had been acknowledged but not yet replicated: at asynchronous replication on a local network that is typically zero to a few writes per second of the lag window.
3. *Run.* In one terminal start the writer for 60 s: `docker compose -f infra/compose/redis.yml exec -T sentinel1 sh /tmp/l11-writer.sh 60`. At t = 20 s from a second terminal run `docker compose -f infra/compose/redis.yml stop redis`. After the writer ends:

   ```sh
   docker compose -f infra/compose/redis.yml exec -T sentinel1 sh -c 'wc -l < /tmp/l11-acked.log; tail -1 /tmp/l11-acked.log'
   docker compose -f infra/compose/redis.yml exec -T redis-replica redis-cli get counter
   docker compose -f infra/compose/redis.yml exec -T sentinel1 redis-cli -p 26379 sentinel get-master-addr-by-name mymaster
   ```

   Outage window: the largest gap between consecutive timestamps in the log (`awk 'NR>1{g=$1-p; if(g>m)m=g}{p=$1}END{print m}'`). Lost acknowledged writes: number of acknowledged `INCR` replies minus the final `counter` on the new primary, only if the final value is smaller than the last acknowledged value; also look for repeated values (the counter went backwards).
4. *Recover the old primary.* `docker compose -f infra/compose/redis.yml start redis` and observe that it rejoins as a replica of the new primary (`redis-cli info replication` shows `role:slave`), and the writes it had that were not replicated are discarded by the resync.
5. *Bound the loss.* Set `min-replicas-to-write 1` and `min-replicas-max-lag 5` on the primary (`redis-cli config set ...`) and rerun. When the replica is cut off (stop the replica instead of the primary) the primary refuses writes (`NOREPLICAS`), trading availability for bounded loss. Measure the write error rate during the replica outage.
6. *Use `WAIT`.* Repeat the primary-failure run with the `wait` variant of the writer (every write followed by `WAIT 1 100`). A write acknowledged with a returned count of at least 1 is on at least two nodes, so it should survive a failover of the primary (`WAIT` does not make Redis strongly consistent: a failover may still select a different replica in a multi-replica setup, and an acknowledged write can still be lost; with one replica it is the strongest you can do here). Record the throughput cost (writes per second with and without `WAIT`).

**What to measure.** Write outage window (seconds), acknowledged-but-lost writes (count and per second of lag), time until the old primary rejoins, throughput with `WAIT`.

**Expected observations.** Outage window about 6 to 15 s (5 s `down-after` plus election and promotion; hardware- and timing-dependent; `failover-timeout` of 15 s bounds the failover attempt). Loss: zero to a few acknowledged writes with asynchronous replication on a lightly loaded local host; it grows with write rate and replication lag, so raise the writer's rate (several parallel writers) to make it visible. With `WAIT 1 100` the lost count is zero in this single-replica setting and throughput drops (each write waits a replication round trip). `min-replicas-to-write` makes the primary reject writes when the replica is gone.

**Break it.** Partition the primary from the replica and Sentinels but keep it reachable by one client: `docker network disconnect` the primary from the compose network (find the network with `docker network ls | grep sdm-redis`) while a second writer keeps writing directly to the old primary's published port 6379 from the host. After the failover heal the partition and compare the two writers' totals: writes accepted by the isolated old primary are lost on rejoin. This is the split-brain write loss that `min-replicas-to-write` limits.

**Reflection.**

1. Which part of the outage window is a tunable (and what do you trade by lowering `down-after-milliseconds`)?
2. Why did the old primary's unreplicated writes disappear rather than merge?
3. For a cache, which of these settings would you choose? For a lock or a counter that backs money?

**Cleanup.** `docker network connect` any disconnected container back (or `docker compose -f infra/compose/redis.yml down -v` and recreate), then `docker compose -f infra/compose/redis.yml down -v; rm -f /tmp/l11-writer.sh`.

---

## Tool requests

Capabilities that would sharpen these labs but are **not** in `tools/CONTRACT.md` (do not rely on them; the labs above work around each):

1. `sdm backend`: an option to discard queued requests whose client has disconnected or whose `X-Deadline-Ms` budget has expired, with a counter of such discards (Lab 3 measures the wasted work only indirectly; Lab 9's leaf cannot abort).
2. `sdm backend`: a `GET /__admin/stats` field splitting `served` into `served_ok` and `served_error`, and counting requests whose response write failed because the client had gone (abandoned work).
3. `sdm backend`: an outbound mode (`downstream URL`, attempts, timeout) so the labs would not need a hand-written `tier` service.
4. `sdm load http`: a `--seed` flag and a per-request unique-header option (for example `--header "Idempotency-Key: {uuid}"`) so that Lab 10 and the project can drive many *distinct* idempotency keys at a controlled rate without a shell loop.
5. IMPLEMENTED: `sdm load http`: a `--retries N --retry-budget PCT` client-side retry option, for reproducing client-driven retry storms (Lab 3, project S11) without a separate tool.
6. `sdm proxy`: a fault `after_bytes_close_direction` (upstream-to-client or client-to-upstream), so that "commit succeeded, response lost" can be injected deterministically in Lab 10.
7. IMPLEMENTED: `sdm util`: `sdm util slo --good-status 2xx --latency-ms 300 FILE` to compute SLI, burn rate and budget consumed from `--out` JSON-lines directly (Labs 1, 5 and the project currently use `jq`).
