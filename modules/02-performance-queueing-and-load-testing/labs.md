# Module 02 labs: Performance, queueing theory and load testing

Eleven labs. Do them in order the first time: labs 1-3 use only the simulator (no servers), labs 4-6 add a real process and a real load generator, labs 7-9 cover measurement pitfalls and scaling curves, labs 10-11 are the capacity-planning rehearsal for `project.md`.

Every lab states a **falsifiable expectation** (a prediction you make before running) and a **Break it** step. Numbers marked "hardware-dependent" will move with your CPU, Docker VM size and background load: your job is to check the *shape* and the *ratios*, and to record the exact values you got. Keep a lab notebook (one markdown file per lab) with: date, git SHA of this repo, commands, seeds, raw numbers, verdict.

Language policy: whenever you must write a program (a closed-loop client, an aggregator, a histogram tool) the lab specifies behaviour through HTTP, files and CLI output. Use any language you like.

---

## 0. Common setup (do once)

```sh
# From the repo root. Build the toolbox and put it on PATH.
cd tools && cargo build --release && cd ..
export PATH="$PWD/tools/target/release:$PATH"
sdm --help                       # sanity check
which jq curl awk                # jq is used to read JSON reports; any JSON tool works

# Helper: set backend config at runtime. Usage: cfg PORT '{"max_concurrent":8}'
cfg() { curl -fsS -X POST "http://localhost:$1/__admin/config" -H 'Content-Type: application/json' -d "$2"; echo; }
# Helper: read backend stats. Usage: stats PORT
stats() { curl -fsS "http://localhost:$1/__admin/stats"; echo; }
# Helper: one summary line from a --report json file.
summ() { jq -r '[.sent,.completed,.ok_2xx,.dropped_client,.achieved_rps,.latency_ms.p50,.latency_ms.p99,.latency_ms.p999,.latency_ms.max]|@tsv' "$1"; }
```

Notes that apply to every lab:

* **Validity checks for every load run** (from the lesson, section 14): `dropped_client` is 0, `achieved_rps` is within 2% of the target, and the generator process uses well under one core (watch `top`). If any check fails the run says nothing about the server; fix the harness and rerun.
* `sdm load http` writes its final report to **stdout** with `--report json` and writes JSON-lines to `--out FILE`. The JSON field names used below (`.latency_ms.p99`, `.achieved_rps`, `.dropped_client`, `.status_counts`) are the ones listed in `tools/CONTRACT.md`; if your build nests them differently, adapt the `jq` filters once in the `summ` helper.
* Latency settings in `sdm backend` are applied per request; `max_concurrent` and `queue_len` turn it into an M/G/c/(c+queue_len) system with capacity `max_concurrent / mean_service_time`. Before lab 4 confirm with one `curl -w '%{time_total}\n' http://localhost:9000/` that `latency_ms` applies to `GET /` in your build; if it only applies to `/work`, use `/work?ms=N` (constant latency) and note it under Tool requests.
* `--seed` is accepted by every `sdm` subcommand (default 42). Labs pass it explicitly so that simulator and generator output is reproducible. The load generator and backend are not bit-reproducible (real clocks and schedulers), so for those labs you repeat runs and report spread instead.
* Run the generator and the server on the same machine only if you accept the caveat from lesson section 10.4. Keep total offered load low enough that the generator stays under 50% of a core.
* Ports used: backend 9000 (single), 9201-9300 (many backends, lab 8), haproxy stack 8080/8404/9101-9104, Postgres 5432, proxy 9100 (admin 9190).

---

## Lab 1: Little's law, three ways

**Goal.** Verify L = lambda * W on a simulated queue, on a live server (in-flight count versus rate times latency), and on a client with a concurrency cap (throughput = concurrency / latency).

**Prerequisites.** Section 0 setup. No containers.

**Setup.**

```sh
sdm sim queue --help    # note the units of the printed times (ms or s) and the --duration semantics
```

**Tasks.**

1. *Simulator.* Run three configurations (mu is per-server service rate, mean service time 10 ms). `--duration` is simulated time; use 2000s.

   ```sh
   sdm sim queue --arrival-rate 50  --service-rate 100 --servers 1 --duration 2000s --seed 11
   sdm sim queue --arrival-rate 300 --service-rate 100 --servers 4 --duration 2000s --seed 11
   sdm sim queue --arrival-rate 700 --service-rate 100 --servers 8 --duration 2000s --seed 11
   ```

   For each, take the printed mean sojourn time W and compute L = lambda * W. Then compute the theoretical W from M/M/c (Erlang C, lesson 4.3) and compare. Also compute the mean number *waiting*, Lq = lambda * Wq, and the mean number *in service*, lambda * E[S] = rho * c.
2. *Live server, no queueing.* Start one backend with constant 50 ms latency and no concurrency limit, then offer 400 req/s.

   ```sh
   sdm backend --port 9000 --name solo &
   sdm util wait-http http://localhost:9000/health --timeout 30s
   sdm load http --url 'http://localhost:9000/work?ms=50' --rps 400 --duration 60s --warmup 5s --concurrency 2000 --report json > l1_live.json &
   # While it runs, sample in_flight at about 10 Hz for 30 seconds:
   for i in $(seq 300); do curl -fsS http://localhost:9000/__admin/stats | jq -r .in_flight; sleep 0.1; done > l1_inflight.txt
   wait
   sdm util histogram l1_inflight.txt
   summ l1_live.json
   ```

   Predict L = 400 * 0.050 = 20 before looking. Compare the mean of `l1_inflight.txt` with 20, and compare the measured mean latency (`.latency_ms.mean`) with `mean_in_flight / achieved_rps`.
3. *Client concurrency cap.* Keep the same backend. Offer 2,000 req/s but cap the generator at 64 in-flight requests. Little's law says throughput <= 64 / 0.050 = 1,280 req/s.

   ```sh
   sdm load http --url 'http://localhost:9000/work?ms=50' --rps 2000 --concurrency 64 --duration 30s --warmup 5s --report json | tee l1_cap.json | jq '{achieved_rps, dropped_client, p50: .latency_ms.p50}'
   ```

4. *Pool arithmetic.* A service handles 2,000 req/s and each request holds a database connection for 8 ms. Compute the mean number of connections in use (Little's law on the pool boundary) and the pool utilization for a pool of 20. Then use `sdm sim queue --arrival-rate 2000 --service-rate 125 --servers 20 --duration 200s --seed 11` to see the *queueing delay in the pool itself*.

**What to measure.** Printed mean sojourn W and wait Wq per sim run; `in_flight` samples (mean, p99); `achieved_rps`, `latency_ms.mean`, `dropped_client` for live runs.

**Expected observations (hardware-dependent only in task 2-3).**

* Task 1: W = 20.0 ms, 15.1 ms and 16.4 ms (theory: 20.0, 15.09, 16.35), so L = 1.00, 4.53 and 11.45. Simulated values agree within 1-3%. Of those L values, rho * c = 0.5, 3.0 and 7.0 are in service and the rest (0.5, 1.53, 4.45) are waiting.
* Task 2: mean in-flight 19-21 (sleeping handlers add sub-millisecond overhead). The two latency estimates agree within 5%.
* Task 3: `achieved_rps` is about 1,200-1,280 (just under the cap, because request overhead adds to the 50 ms), `dropped_client` is about 700-800 per second of the run, and p50 latency stays near 50-55 ms. The cap shows up as *dropped client requests*, not as latency, which is exactly why a nonzero `dropped_client` invalidates a run.
* Task 4: L = 2000 * 0.008 = 16 connections, 80% pool utilization. The simulator reports a mean wait of about 0.5 ms for the pool of 20 at rho = 0.8 (Erlang C: P(wait) = 0.26, Wq = 0.51 ms), small in absolute terms but 6% of an 8 ms hold time, and it grows steeply above 90% utilization.

**Break it.** Stop being stable: offer 600 req/s against `max_concurrent` 16 with a 50 ms constant latency (capacity 320 req/s):

```sh
cfg 9000 '{"max_concurrent":16,"queue_len":100000}'
sdm load http --url 'http://localhost:9000/work?ms=50' --rps 600 --duration 20s --concurrency 20000 --timeout 60s --interval 1s
```

Apply L = lambda * W over the first 5 seconds, then over the whole run. Explain why Little's law "fails" here (the system is not stable: arrivals exceed departures, so L keeps growing and the long-run condition does not hold) and what `in_flight`, `queue_depth` do each second.

**Reflection.**

1. Which boundary did you draw in each task (whole service, queue only, servers only, pool)? Give L and W for each.
2. If `in_flight`, `rps` and mean latency from three dashboards disagree by 2x, what does Little's law tell you about the data?
3. Why is the client-side cap a *throughput* limit while the server-side `max_concurrent` is a *latency* limit (until its queue fills)?

**Cleanup.**

```sh
pkill -f 'sdm backend' ; rm -f l1_*.json l1_inflight.txt
```

---

## Lab 2: The hockey stick

**Goal.** Reproduce the M/M/1 utilization-latency curve and find the utilization at which an SLO breaks.

**Prerequisites.** Section 0. Simulator only.

**Tasks.**

1. Sweep rho from 0.3 to 0.98 for one server with mean service time 10 ms (mu = 100/s). Short runs are fine below 0.9; use long runs above:

   ```sh
   for r in 0.30 0.50 0.70 0.80 0.90 0.95 0.98; do
     lam=$(awk -v r=$r 'BEGIN{print r*100}')
     dur=2000s; [ "$(awk -v r=$r 'BEGIN{print (r>=0.95)}')" = 1 ] && dur=40000s
     echo "== rho=$r lambda=$lam"
     sdm sim queue --arrival-rate $lam --service-rate 100 --servers 1 --service-dist exp --duration $dur --seed 11
   done | tee l2_sweep.txt
   ```

2. Fill a table: rho, mean sojourn W, p50, p99, mean wait. Add theory columns: W = 10 ms / (1 - rho) and p99 = 4.605 * 10 ms / (1 - rho). Plot W and p99 against rho (any tool; ASCII is fine) and mark the knee as the rho at which W reaches 3x the service time.
3. Convergence: rerun rho = 0.98 with `--duration 400s`, `2000s` and `40000s` and three different seeds each (`--seed 1`, `--seed 2`, `--seed 3`). Record the spread of mean wait.
4. SLO inversion: given an SLO of "p99 sojourn <= 100 ms" for this server, solve for the maximum rho analytically (4.605 * 10 / (1 - rho) <= 100) and confirm in the simulator by bisecting `--arrival-rate` (about 4 runs).

**What to measure.** Mean W, p50, p99, utilization reported, drop rate (should be 0), and for task 3 the max/min ratio of mean wait across seeds.

**Expected observations.**

| rho | W (ms), theory | p99 (ms), theory |
|---|---|---|
| 0.30 | 14.3 | 65.8 |
| 0.50 | 20.0 | 92.1 |
| 0.70 | 33.3 | 153.5 |
| 0.80 | 50.0 | 230.3 |
| 0.90 | 100 | 460.5 |
| 0.95 | 200 | 921 |
| 0.98 | 500 | 2,303 |

* Simulation matches within 1-3% up to rho = 0.9 with 2000 s runs. At 0.95-0.98 short runs undershoot the mean by 5-30% and the seed-to-seed spread is large (factor 1.3-2 at 400 s, under 10% at 40,000 s). The closer to the knee, the longer you must run.
* The curve is flat then vertical: going from rho 0.5 to 0.9 multiplies W by 5.0, and from 0.9 to 0.98 by another 5.0.
* Task 4: 4.605 * 10 / (1 - rho) <= 100 gives 1 - rho >= 0.4605, so rho <= 0.5395 (about 54 req/s). The simulator agrees within a few percent, and the p99 SLO is blown at roughly *half* the server's capacity.

**Break it.** Make arrivals burstier than Poisson, which the contract's simulator cannot do directly, using the real server instead: start `sdm backend` with `max_concurrent` 1 and constant 10 ms service, then offer the same *average* 70 req/s once as steady `--rps 70` and once as a square wave of 140 req/s for 5 s and 0 req/s for 5 s (`--rps-profile "0s:140,5s:140,5.1s:0,10s:0,10.1s:140,..."`, repeated to 60 s). Compare p99. This is Kingman's c_a^2 term; record it as evidence and list the missing simulator capability under Tool requests.

**Reflection.**

1. What is the p99/mean ratio at rho = 0.5 and at rho = 0.95? Which of the two is driven by queueing and which by the service-time distribution?
2. Why does the knee depend on the SLO (a percentile and a threshold), not only on the service rate?
3. If you must run at rho 0.9 for cost reasons, which term in Kingman's formula can you still attack?

**Cleanup.** `rm -f l2_sweep.txt`.

---

## Lab 3: Pooling and service-time variability

**Goal.** Show that one shared queue with c servers beats c separate queues, that larger pools run hotter at the same latency, and that service-time variability (c_s^2) multiplies waiting as Pollaczek-Khinchine predicts.

**Prerequisites.** Section 0. Simulator only.

**Tasks.**

1. *Pooling at rho = 0.9, service time 10 ms.*

   ```sh
   sdm sim queue --arrival-rate 90   --service-rate 100 --servers 1  --duration 4000s --seed 11
   sdm sim queue --arrival-rate 360  --service-rate 100 --servers 4  --duration 4000s --seed 11
   sdm sim queue --arrival-rate 1440 --service-rate 100 --servers 16 --duration 4000s --seed 11
   ```

   Then model "four separate queues, requests assigned to a queue at random": that is four independent M/M/1 queues each with arrival 90 req/s. Run the first command once more (it is the answer for one of the four queues) and write down why the other three give the same number.
2. *Run hotter when the pool is big.* For c = 16, find the rho at which the **p99 sojourn** first exceeds 100 ms (SLO), by bisection on `--arrival-rate`. Repeat for c = 1 and c = 4.
3. *Variability.* With one server, rho = 0.8 (arrival 80, service 100, 10 ms mean), run the three service distributions:

   ```sh
   for d in const exp lognormal:0.5 lognormal:1.0 lognormal:1.5; do
     echo "== $d"; sdm sim queue --arrival-rate 80 --service-rate 100 --servers 1 --service-dist $d --duration 20000s --seed 11
   done
   ```

   Compute the Pollaczek-Khinchine mean wait Wq = rho/(1-rho) * (1 + c_s^2)/2 * E[S], with c_s^2 = 0 for const, 1 for exp, e^(sigma^2) - 1 for lognormal(sigma).

**What to measure.** Mean wait, P(wait > 0) if printed (else infer from p50 wait), p99 sojourn. For lognormal runs check the printed mean service time (the contract does not promise the lognormal is mean-preserving; if the sim's mean service time differs from 10 ms, normalize before comparing with P-K).

**Expected observations.**

* Task 1: mean wait about 90 ms, 19.7 ms and 3.7 ms for c = 1, 4, 16 (theory 90.0, 19.69, 3.70). Four separate queues at 0.9 each give 90 ms mean wait, **the same as c = 1**, not the pooled 19.7 ms.
* Task 2 (hardware-independent, simulator): the p99 SLO of 100 ms is crossed at rho of about 0.54 for c = 1 (analytic: 4.605 * 10/(1 - rho) <= 100), about 0.87 for c = 4, and about 0.97 for c = 16 (exact M/M/c values: 0.539, 0.875, 0.968; the p99 floor is 46 ms, the exponential service p99 of 4.6 * 10 ms, and queueing adds the rest). Near rho = 0.97 the simulator needs 40,000 s runs to be trusted.
* Task 3: Wq about 20 ms (const), 40 ms (exp), 25.7 ms (sigma 0.5), 54.4 ms (sigma 1.0), 189.8 ms (sigma 1.5) from P-K, assuming mean service time is held at 10 ms. Simulated within 5% except sigma 1.5, where a 20,000 s run is still noisy (heavy tail: variance of the sample mean is large; expect +-15%).

**Break it.** Create head-of-line blocking: in the lognormal sigma 1.5 run add `--queue-limit 50` (M/G/1/K) and compare the drop rate and p99 with the unbounded run. Then reduce the variability by hand, running the same total work as two classes: a fast class (const 5 ms) and a slow class (const 100 ms, 5% of requests) in one shared queue versus split queues. The contract's simulator has one service distribution per run; emulate the mix with the live backend (`latency_ms.dist = bimodal`, `max_concurrent = 4`) and two backends with split traffic, and note the missing simulator feature under Tool requests.

**Reflection.**

1. Where in real systems is the "single shared queue" realized (thread pool, connection pool, load balancer algorithm)? Where is it silently broken into c queues?
2. Pooling does not reduce the p99 *floor*. What does reduce it?
3. A service has p99 service time 10x the mean. What does that do to the safe utilization compared with a constant service time?

**Cleanup.** Nothing to remove.

---

## Lab 4: Find the knee of a real server

**Goal.** Measure the throughput-latency curve of `sdm backend` with a step ramp, locate the knee and X_slo, and compare with the M/M/8 prediction made *before* the run.

**Prerequisites.** Section 0. Optional: `docker compose -f infra/compose/postgres.yml up -d` for the SQL analysis in task 5.

**Setup.**

```sh
sdm backend --port 9000 --name solo &
sdm util wait-http http://localhost:9000/health --timeout 30s
cfg 9000 '{"latency_ms":{"dist":"exp","mean":20},"max_concurrent":8,"queue_len":64}'
curl -s -w '%{time_total}\n' http://localhost:9000/ ; stats 9000
```

Capacity prediction: c / S = 8 / 0.020 = **400 req/s**.

**Tasks.**

1. *Write the hypothesis first* in your notebook: predicted X_slo for "p99 <= 200 ms and error rate <= 0.1%" and the predicted knee (use the M/M/8 numbers from the lesson, section 11.2: p99 about 96 ms at rho 0.7, 103 at 0.8, 114 at 0.85, 142 at 0.9, 247 at 0.95).
2. *Step ramp.* One 70 s run per step (10 s warm-up excluded), three repeats each for the steps from 280 upward:

   ```sh
   echo "target_rps,achieved_rps,p50_ms,p99_ms,p999_ms,ok_2xx,sent,rej_503,dropped_client" > l4_steps.csv
   for rep in 1 2 3; do for r in 100 200 280 320 340 360 380 400 440; do
     sdm load http --url http://localhost:9000/ --rps $r --duration 70s --warmup 10s --concurrency 2000 --timeout 2s --report json > l4_${r}_${rep}.json
     jq -r --argjson t $r '[$t,.achieved_rps,.latency_ms.p50,.latency_ms.p99,.latency_ms.p999,.ok_2xx,.sent,(.status_counts["503"]//0),.dropped_client]|@csv' l4_${r}_${rep}.json >> l4_steps.csv
     sleep 10      # let the queue drain between steps
   done; done
   ```

   (Repeats 2 and 3 only matter near the knee; if time is short run reps 2-3 for 320-400 only.)
3. *Server-side view.* During a 380 req/s run, sample `stats 9000` once per second: record `in_flight`, `queue_depth`, `rejected`. Find the first step at which `queue_depth` is nonzero for more than 10% of samples. That is the knee by the saturation definition.
4. *Per-second view of one run.* `sdm load http ... --rps 380 --duration 120s --report json --out l4_380.jsonl > /dev/null; sdm util tail-lat --window 1s < l4_380.jsonl | head -60`. Do p99 values wobble more than p50? By how much?
5. *SQL analysis.* Load the CSV into Postgres and compute X_slo and the growth factor between steps:

   ```sh
   docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app app <<'SQL'
   DROP TABLE IF EXISTS l4_steps;
   CREATE TABLE l4_steps (
     target_rps int, achieved_rps numeric, p50_ms numeric, p99_ms numeric, p999_ms numeric,
     ok_2xx bigint, sent bigint, rej_503 bigint, dropped_client bigint);
   SQL
   docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app app -c "\copy l4_steps from stdin csv header" < l4_steps.csv
   docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app app <<'SQL'
   -- median of the repeats per step
   DROP VIEW IF EXISTS l4_med;
   CREATE VIEW l4_med AS
   SELECT target_rps,
          count(*) AS reps,
          (percentile_cont(0.5) WITHIN GROUP (ORDER BY p99_ms))::numeric AS p99_ms,
          (percentile_cont(0.5) WITHIN GROUP (ORDER BY p50_ms))::numeric AS p50_ms,
          sum(sent - ok_2xx)::numeric / sum(sent) AS err_frac,
          max(dropped_client) AS dropped
   FROM l4_steps GROUP BY target_rps;

   -- growth of p99 between consecutive steps
   SELECT target_rps, round(p50_ms,1) AS p50, round(p99_ms,1) AS p99,
          round(p99_ms / lag(p99_ms) OVER (ORDER BY target_rps), 2) AS p99_growth,
          round(err_frac * 100, 3) AS err_pct
   FROM l4_med ORDER BY target_rps;

   -- X_slo: highest step before the first step that violates the SLO
   WITH first_bad AS (
     SELECT min(target_rps) AS r FROM l4_med
     WHERE p99_ms > 200 OR err_frac > 0.001 OR dropped > 0)
   SELECT max(m.target_rps) AS x_slo
   FROM l4_med m, first_bad f
   WHERE m.target_rps < coalesce(f.r, 2147483647);
   SQL
   ```

**What to measure.** Per step: achieved_rps, p50, p99, p999, error fraction, 503 count, `dropped_client`; server side: `in_flight`, `queue_depth`, `rejected`; derived: X_slo, the knee step, the p99 growth factor per step.

**Expected observations (hardware-dependent; shapes and ratios are not).**

* Below 280 req/s p50 is 20-25 ms and p99 is 90-110 ms: the p99 floor is the exponential service-time tail (4.6 * 20 ms = 92 ms), flat across rho 0.25-0.7.
* p99 rises about 5-10% from 280 to 320, about 10% 320 to 340, 20-25% 340 to 360, 70% 360 to 380 (about 140 to 250 ms), and above 400 req/s `achieved_rps` saturates near 380-400 while 503s appear (the queue is bounded at 64).
* X_slo for p99 <= 200 ms lands around 350-375 req/s (theory about 372) on an unloaded desktop, 5-25% lower on a busy laptop (scheduler jitter and loopback overhead add a few ms and shrink the usable range). Saturation throughput is within 5% of 400.
* The median step at which queue_depth is persistently nonzero is within one step of the step where p99 growth exceeds 1.5x.
* Run-to-run p99 spread near the knee (380 req/s) is large: 15-40%. Below 300 req/s it is about 5-10%.

**Break it.** Make the server's capacity a moving target: in the middle of a 380 req/s run (about t = 30 s), switch to `cfg 9000 '{"latency_ms":{"dist":"exp","mean":26}}'` (capacity drops to about 308 req/s) and restore at t = 60 s. Predict the queue growth rate (380 - 308 = 72 req/s) and the drain time after restoring (backlog / (400 - 380)), then compare with the per-second view. The bounded queue (64) caps the backlog, so predict the 503 fraction during the slowdown as roughly 1 - 308/380 = 19%.

**Reflection.**

1. Why is X_slo lower than the saturation throughput, and which of the two goes in a capacity plan?
2. How many repeats would you need to claim "p99 improved by 10%" at 380 req/s?
3. What would the curve look like if the load generator were closed-loop with 64 workers?

**Cleanup.**

```sh
pkill -f 'sdm backend'; rm -f l4_*.json l4_*.jsonl l4_steps.csv
docker compose -f infra/compose/postgres.yml down -v
```

---

## Lab 5: Bounded queues, rejection, goodput and congestion collapse

**Goal.** Quantify what a bounded queue does under overload (rejected fraction ~ 1 - 1/rho, bounded latency), and show that an unbounded queue plus a client timeout destroys goodput.

**Prerequisites.** Section 0; backend from lab 4 (restart it fresh).

**Setup.**

```sh
sdm backend --port 9000 --name solo &
sdm util wait-http http://localhost:9000/health --timeout 30s
cfg 9000 '{"latency_ms":{"dist":"exp","mean":20},"max_concurrent":8,"queue_len":16}'
```

Capacity 400 req/s. Maximum queueing wait is about queue_len * S / c = 16 * 20 / 8 = 40 ms.

**Tasks.**

1. *Bounded overload sweep.* Offer 480, 600 and 800 req/s for 60 s each (10 s warm-up). Record `ok_2xx/s`, 503 fraction, and latency percentiles of the 2xx responses. Predict the 503 fraction as 1 - 400/offered: 16.7%, 33.3%, 50%.
2. *Per-second view at 600 req/s.* `--interval 1s`. Is the behaviour stationary from the second second onward?
3. *Unbounded queue plus client timeout.* Reconfigure and run at 120% load with a 1 s client timeout:

   ```sh
   cfg 9000 '{"queue_len":100000}'
   sdm load http --url http://localhost:9000/ --rps 480 --duration 60s --timeout 1s --concurrency 5000 --interval 1s
   ```

   Predict when goodput collapses: the backlog grows at 80 req/s, waiting time exceeds 1 s when the backlog is 400 requests (400 / 400 req/s = 1 s), so after 400/80 = **5 s**. Compare with `ok_2xx` per interval and with `stats 9000` (`served` still increments at about 400/s).
4. *Fix it with the queue size.* Choose a `queue_len` so that the maximum queueing wait is at most 25% of a 200 ms p99 SLO (50 ms): queue_len = 50 ms * 8 / 20 ms = 20. Run task 3 again with `queue_len` 20 and compare goodput.

**What to measure.** Per interval: sent, ok_2xx, 503 count, errors.timeout, p99 of 2xx; server: `served`, `rejected`, `queue_depth`.

**Expected observations.**

* Task 1: ok throughput 380-400 req/s at every offered rate (goodput flat at capacity); 503 fractions within 3 points of 17%, 33%, 50%; 2xx p50 30-60 ms and p99 100-300 ms at all three rates (bounded, does *not* grow with offered load).
* Task 3: for about the first 4-6 s the interval `ok_2xx` is about 400/s with rising latency; then `ok_2xx` falls to near 0 and `errors.timeout` is about 480/s, while `served` on the server keeps rising (the server does useless work; if your backend cancels work for disconnected clients, `served` flattens: note which). Collapse time within a factor of 1.5 of 5 s (hardware-dependent).
* Task 4: goodput stays near 400 req/s with about 17% 503s; p99 of 2xx stays under 200 ms.

**Break it.** Add the amplifier: write a client wrapper (any language, behaviour only) that on a 503 or timeout retries up to 2 more times immediately. Specified as: an HTTP load generator with parameters url, rps, duration and max-retries (2), that writes one line per *attempt* `ts_ms,attempt,status,latency_ms`. Offer 400 req/s (100% load, no overload) to the bounded server and then pause the server's service for 5 s via `cfg 9000 '{"latency_ms":{"dist":"const","mean":2000}}'` followed by restoring exp 20. Show the attempt rate over time and whether the system recovers on its own. Predict the peak attempt rate (up to 3x) and note whether the bounded queue prevents a metastable state.

**Reflection.**

1. Why is "increase the timeout" or "increase the queue" the wrong reaction to 503s?
2. Which is better for a user-facing request that has already waited 2 s: serve it, or drop it? What does LIFO change?
3. At what offered load does a bounded queue start to reject, and why is the rejection fraction exactly the surplus (1 - 1/rho) for large queues?

**Cleanup.** `pkill -f 'sdm backend'`.

---

## Lab 6: Coordinated omission, reproduced

**Goal.** Measure the same server with a closed-loop client and with `sdm load http` (open loop) under an injected stall, and quantify how much tail latency the closed loop hides.

**Prerequisites.** Section 0.

**Setup.**

```sh
sdm backend --port 9000 --name solo &
sdm util wait-http http://localhost:9000/health --timeout 30s
sdm proxy --listen :9100 --upstream localhost:9000 --admin :9190 &
curl -s localhost:9190/faults ; echo
```

All traffic goes through the proxy at port 9100, so you can inject and remove a stall without touching the server.

**Closed-loop client specification (write it in any language).** `closed-loop URL WORKERS DURATION_S OUTFILE`: starts WORKERS threads/tasks/processes, each doing `loop { t0 = now(); GET URL; record (now() - t0) in milliseconds }` until DURATION_S elapses, with no think time and no pacing. Writes one latency per line to OUTFILE. Acceptance: with the server idle and 1 worker against `/work?ms=5`, you see between 100 and 200 requests per second per worker; `sdm util histogram OUTFILE` runs on the file.

**Tasks.**

1. Run each client for 30 s against `http://localhost:9100/work?ms=5`. Create the stall 10 s after the start by raising proxy latency for 2 s:

   ```sh
   stall() { sleep 10; curl -fsS -X POST localhost:9190/faults -d '{"latency_ms":2000}' >/dev/null; sleep 2; curl -fsS -X DELETE localhost:9190/faults >/dev/null; }
   # closed loop, 1 worker
   stall & ./closed-loop 'http://localhost:9100/work?ms=5' 1 30 closed1.txt; wait
   # closed loop, 32 workers
   stall & ./closed-loop 'http://localhost:9100/work?ms=5' 32 30 closed32.txt; wait
   # open loop at 100 req/s
   stall & sdm load http --url 'http://localhost:9100/work?ms=5' --rps 100 --duration 30s --concurrency 1000 --timeout 10s --report json --out open.jsonl > open.json; wait
   sdm util histogram closed1.txt; sdm util histogram closed32.txt; summ open.json
   wc -l closed1.txt closed32.txt
   ```

2. Tabulate n, p50, p99, p99.9, max for the three runs. Compute the fraction of requests slower than 1 s in each.
3. Predict first: the open loop schedules 100 req/s * 2 s = 200 requests inside the stall window; each of them is delayed by about the injected latency, so about 6-7% of 3,000 requests are slow.
4. Re-run the open loop with `--concurrency 8` and see `dropped_client` (the generator's own coordinated omission by capping in-flight work); explain why the contract counts it separately.

**What to measure.** n (samples), p50, p99, p99.9, max, slow fraction (> 1 s), `dropped_client`.

**Expected observations.**

* Closed loop, 1 worker: 4,000-6,000 samples; p50 about 5-7 ms; p99 and p99.9 stay at about 5-10 ms (1-2 slow samples out of thousands, below the 0.1% needed to move p99.9); max about 2-4 s. Reported "p99" is 200-400 times lower than what users saw.
* Closed loop, 32 workers: about 30x more samples, but still only about 32-64 slow samples (about 0.03-0.05% of all); p99.9 is at most borderline. Adding workers does not fix the omission; all workers stall together.
* Open loop: n = about 3,000 minus warm-up (no warm-up used here), slow fraction about 6-7% (up to about 8% if the proxy delay applies in both directions), p50 about 5-7 ms, p99 about 2,000-4,000 ms.
* `--concurrency 8` run: `dropped_client` is in the hundreds, the generator itself stopped sending: invalid run.
* The proxy delays are not a FIFO freeze; a true freeze (GC pause) adds a backlog-drain tail, as in lesson section 12.3. The conclusion is the same in kind.

**Break it.** Use the correct tool wrongly: run `sdm load http --keepalive off --concurrency 4 --rps 500 --duration 30s ...` against the unstalled server, then raise concurrency to 2000. Explain the difference in `dropped_client` and in achieved_rps (connection setup cost times in-flight cap).

**Reflection.**

1. State the two requirements (schedule on a clock, measure from intended time) and say which one the 32-worker closed loop violates.
2. When is a closed-loop measurement *correct*? Give a real client for which it is.
3. Why can post-hoc correction (back-filling expected samples) never be exactly right?

**Cleanup.**

```sh
pkill -f 'sdm proxy'; pkill -f 'sdm backend'; rm -f closed*.txt open.json open.jsonl
```

---

## Lab 7: Percentiles that lie

**Goal.** Show that percentiles cannot be averaged, that histograms can be merged, that the tail needs samples, and that errors and fast failures flatter latency.

**Prerequisites.** Section 0. Data volume: quick path 1M rows, full path 20M-100M rows (the same commands; the generator streams, and `awk` and `sdm util histogram` use constant memory; 100M rows is about 9-10 GB of CSV: use `/tmp` or a scratch disk).

**Setup.**

```sh
sdm gen events --count 1m --seed 7 --no-header --out events.csv      # quick path
# full path: sdm gen events --count 50m --seed 7 --no-header --out events.csv
head -3 events.csv        # columns: ts,user_id,session_id,event_type,page,device,country,latency_ms
cut -d, -f8 events.csv > lat_all.txt
sdm util histogram lat_all.txt
```

**Tasks.**

1. *Average of percentiles versus percentile of the union.* Split the latencies by device (column 6) into one file per device, compute each device's p99 and its row count, then the traffic-weighted mean of the per-device p99s, and compare with the pooled p99:

   ```sh
   awk -F, '{print $8 > ("lat_dev_" $6 ".txt")}' events.csv
   wc -l lat_dev_*.txt
   for f in lat_dev_*.txt; do echo "== $f"; sdm util histogram $f; done
   ```

   Do the same split by country (column 7) for the top 3 countries versus the rest.
2. *Mergeable histogram tool (write it in any language).* `lathist build < values.txt > hist.tsv` writes lines `bucket_upper<TAB>count`, with relative error at most 1% (log-linear buckets with at least 7 mantissa bits, lesson 12.2). `lathist merge a.tsv b.tsv ... > merged.tsv` adds counts. `lathist quantile Q < hist.tsv` prints the quantile. Acceptance: merging per-device histograms and querying p99 gives the pooled p99 from `sdm util histogram lat_all.txt` within 1.5%; building takes O(1) memory per sample (use `top`/`ps` to check RSS is constant between 1M and 20M rows).
3. *Sample size and the tail.* Split `lat_all.txt` into windows of 1,000, 10,000 and 100,000 lines (`split -l 10000 lat_all.txt win10k_`). For each window size compute p99 and p99.9 of every window (`sdm util histogram` per file; adapt to its output format) and report min, median and max across windows. Predict: p99.9 of a 1,000-sample window is determined by a single sample.
4. *Fan-out offline.* Treat consecutive groups of n lines of `lat_all.txt` as one fan-out request that completes at the max of its n samples. For n = 1, 10, 100 compute the fraction of groups whose max exceeds the pooled p99 (`awk` with a counter). Compare with 1 - 0.99^n = 1%, 9.6%, 63.4%. Then repeat using a strided grouping (line i goes to group i mod G) to check whether neighbouring rows are correlated.

**What to measure.** Per-device p99 and counts; weighted mean of p99s; pooled p99; merged-histogram p99 and its error; window spread of p99 and p99.9; slow-group fractions.

**Expected observations (dataset-dependent; confirm the structure, not the numbers).**

* The weighted mean of per-device p99s differs from the pooled p99 by more than 1.5% whenever the devices' latency distributions differ; the unweighted mean of per-device p99s is worse still. The only exact route is merged histograms.
* The merged-histogram p99 matches the pooled p99 within 1% (bucket precision).
* Window spread: p99 of 100k-sample windows varies by a few percent; of 1,000-sample windows by 10-50%; p99.9 of 1,000-sample windows varies by a factor of 2 or more (it is one sample).
* Slow-group fractions: about 1%, 9-10%, 60-65% for n = 1, 10, 100 if rows are independent. If the strided grouping differs materially from consecutive grouping, rows are correlated (and the independence assumption of the formula is wrong for this data); record which you found.

**Break it.** Flatter the data with failures. Append fast failures (latency 0) to the pooled file and watch the percentiles move:

```sh
cp lat_all.txt lat_flat.txt
yes 0 | head -n 430000 >> lat_flat.txt      # about 30% extra "requests" that fail instantly (for 1M rows)
sdm util histogram lat_flat.txt
```

Explain what happened to p50 and p99 and what the right report is (latency of successes and the error rate, side by side). Then do the opposite: append 0.2% of 60,000 ms values and observe which of mean, p99, p99.9, max moves the most.

**Reflection.**

1. Why must a metrics system store histograms (or sketches) rather than precomputed percentiles?
2. How many samples do you need in a window to report p99.9 with a few percent error?
3. A page makes 40 backend calls. What per-call percentile must the SLO use for the page to hit 99% under the bound?

**Cleanup.** `rm -f events.csv lat_*.txt win*_ hist*.tsv`.

---

## Lab 8: Fan-out and hedged requests (The Tail at Scale)

**Goal.** Measure how fan-out multiplies the tail, compare with 1 - (1 - p)^n, then cut the tail with hedged requests and measure the extra load.

**Prerequisites.** Section 0. 100 backend processes on one machine are fine (they sleep).

**Setup.**

```sh
for p in $(seq 9201 9300); do sdm backend --port $p --name b$p >/dev/null 2>&1 & done
sleep 3
for p in $(seq 9201 9300); do cfg $p '{"latency_ms":{"dist":"lognormal","mean":10,"p99_factor":6}}' >/dev/null; done
seq 9201 9300 | sed 's#^#http://localhost:#' > backends.txt
```

**Aggregator specification (write it in any language).** An HTTP server on port 9400:

* `GET /fan?n=N` picks N distinct backends from `backends.txt` uniformly at random, sends `GET /` to all of them concurrently, waits for **all** responses, and returns 200 `{"n":N}`. If any sub-request fails it returns 502.
* `GET /fan?n=N&hedge_ms=H` additionally: for each sub-request, if there is no response after H ms, send a duplicate to a different backend (not already used by this request), take whichever answers first, and cancel (or ignore) the other.
* `GET /__counters` returns `{"subrequests": X, "hedges": Y}` (monotonic counters).
* Acceptance: with all backends set to `{"latency_ms":{"dist":"const","mean":1}}`, `sdm load http --url 'http://localhost:9400/fan?n=100' --rps 20 --duration 30s` has p99 under 25 ms (the aggregator is not the bottleneck) and 0 errors. Restore the lognormal config afterwards.

**Tasks.**

1. *Single call.* Measure one backend directly: `sdm load http --url http://localhost:9201/ --rps 100 --duration 120s --warmup 5s --concurrency 500 --report json > single.json`. Record P50, P95, P99 as `P50_1`, `P95_1`, `P99_1`. (If the backend's lognormal parametrization makes p99 differ from 6x mean, use whatever you measure; the formula only needs "p = fraction slower than P99_1".)
2. *Fan-out.* For n in 1, 10, 50, 100 run `sdm load http --url "http://localhost:9400/fan?n=$n" --rps 20 --duration 180s --warmup 10s --concurrency 500 --report json`. Use the fraction of requests slower than `P99_1` as the observable. `sdm util tail-lat` on a `--out` file, or `jq` on `.latency_ms`: the report gives percentiles, so find the percentile at which the aggregate crosses `P99_1`: for n = 50 it should be near the 60th, for n = 100 near the 37th.
3. *Hedge.* Repeat n = 50 and n = 100 with `hedge_ms=P95_1` (rounded). Read the counters before and after to compute the extra load `hedges / subrequests`.
4. *Budget.* Repeat with `hedge_ms` equal to `P50_1 * 2` and then `P99_1`; plot extra load against tail improvement.

**What to measure.** P50, P95, P99 single; aggregate p50, p90, p99 for each n; fraction slower than `P99_1`; hedge rate; backend `/__admin/stats` p99 service time (to confirm that hedging did not push backends toward saturation).

**Expected observations.**

* Fraction of fan-out requests slower than `P99_1`: about 1%, 9-10%, 38-40%, 62-65% for n = 1, 10, 50, 100 (assuming independent backends, which these are, since they are separate processes sharing only the host).
* Aggregate p50 for n = 100 is close to the single-call p99 (a 63% chance of being at or above it).
* Hedge at P95_1: extra load about 5% (the fraction of calls slower than P95_1). With a lognormal call distribution of p99/mean 6, the per-call tail beyond P99_1 falls from 1% to roughly 0.05-0.2%, so the n = 50 slow fraction falls from about 39% to about 3-10%. The analytic estimate and the measurement agree within the noise of 180 s of 20 req/s (3,600 requests; about 100 slow samples at the 3% level).
* Hedge at 2x P50 (about P75-P80): extra load 20-25%, the tail improves a bit more but the load penalty is large. Hedge at P99_1: only 1% extra load and a much smaller benefit. The best trade is near P95.

**Break it.** Make hedging harmful: push the backends close to saturation. Set `max_concurrent` 2 and `queue_len` 20 on every backend (capacity 2/0.010 = 200 req/s each) and run n = 100 at `--rps 20` (each backend sees about 20 req/s now; first confirm no overload), then raise to `--rps 160` and compare hedged versus unhedged. Hedging adds 5% load only if latency is unchanged; once the system is near saturation, extra load raises latency and the hedge fires more often (positive feedback). Record at which `--rps` hedged p99 becomes worse than unhedged.

**Reflection.**

1. What assumption does 1 - (1 - p)^n make, and what in production breaks it?
2. Why must hedged calls be idempotent, and what bounds the damage a hedge can do to a struggling dependency?
3. Fan-out of 100 with a 99% target: which per-call percentile are you actually buying?

**Cleanup.**

```sh
pkill -f 'sdm backend'; pkill -f aggregator   # stop your aggregator
rm -f backends.txt single.json
```

---

## Lab 9: A scalability curve on a real database (USL fit)

**Goal.** Sweep client concurrency against Postgres with `pgbench`, check Little's law on the closed loop, fit the Universal Scalability Law (alpha, beta), find the peak concurrency, and see retrograde scaling from contention.

**Prerequisites.** Section 0. `sdm load sql` does not exist; `pgbench` ships in the Postgres image.

**Data volume.** Quick path: scale 10 (1M `pgbench_accounts` rows, about 150 MB, fits in `shared_buffers`). Full path: scale 200 (20M rows, about 3 GB, larger than the 256 MB `shared_buffers`: disk and OS cache matter) or scale 1000 (100M rows, about 15 GB, needs free disk and about 15 minutes to initialize).

**Setup.**

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app; do sleep 1; done
PGB() { docker compose -f infra/compose/postgres.yml exec -T -e PGPASSWORD=app postgres pgbench -h localhost -U app "$@" app; }
PGB -i -s 10
docker info --format 'Docker VM CPUs: {{.NCPU}}'
```

**Tasks.**

1. *Read-only sweep.* For N in 1 2 4 8 16 32 64 128, run `PGB -S -c $N -j 4 -T 20` (use `-j` = min(N, 4)), repeat twice, and extract `tps` and `latency average` from the output. Create `usl_ro.csv` with `N,tps`.
2. *Little's law check.* For each run compute N / (tps * latency_avg_in_seconds); a closed loop with no think time has exactly N requests in flight, so the ratio should be about 1.
3. *Fit USL.* Normalize C(N) = tps(N) / tps(1). With C(N) = N / (1 + alpha (N-1) + beta N (N-1)) the transformation y = (N/C - 1)/(N - 1) = alpha + beta * N is linear, so fit a line to the points N >= 2 (least squares in a spreadsheet, or awk):

   ```sh
   awk -F, 'NR>1 && $1>1 {n=$1; c=$2/t1; y=(n/c-1)/(n-1); sx+=n; sy+=y; sxx+=n*n; sxy+=n*y; k++}
            NR>1 && $1==1 {t1=$2}
            END {b=(k*sxy-sx*sy)/(k*sxx-sx*sx); a=(sy-b*sx)/k; printf "alpha=%.4f beta=%.6f Nstar=%.1f\n", a, b, (b>0? sqrt((1-a)/b):-1)}' usl_ro.csv
   ```

   (Put the N=1 row first in the CSV so that `t1` is defined before use. Header line `N,tps`.)
4. *Read-write sweep with contention.* Repeat the sweep with the default TPC-B script (`PGB -c $N -j 4 -T 20`). At scale 10 every transaction updates one of only 10 `pgbench_branches` rows, so row locks serialize them. Fit alpha and beta again.
5. *Scale effect.* Re-initialize at scale 200 (full path), run the read-write sweep again, and compare the curve and the fitted alpha. Fewer collisions, so alpha falls.
6. *Pool-sizing consequence.* With the fitted curve find the N within 5% of peak tps and compare with the rule of thumb "2 x cores + effective spindles" (use `NCPU` from setup).

**What to measure.** tps, average latency, N, fitted alpha, beta, N*; peak tps; `NCPU`.

**Expected observations (hardware-dependent; verify shape).**

* Read-only: tps grows nearly linearly until N about equals the Docker VM's CPU count (4-12), then plateaus; between N = 2 x NCPU and 128 it is flat or declines by 0-15%. Average latency rises roughly linearly with N once saturated (the interactive response time law: R is about N / X).
* Little ratio: 0.95-1.05 (the Postgres client reports latency including its own overhead; larger deviation means a measurement bug).
* USL fit read-only: alpha about 0.02-0.15 (plateau at NCPU looks like contention), beta below 1e-3 (possibly slightly negative from noise; a negative beta means "no retrograde detected in this range", not a physical effect), N* either not finite or well above NCPU.
* Read-write at scale 10: tps peaks at about 8-24 clients (roughly the number of branch rows or CPUs) and declines at 64-128 (row-lock waits), beta clearly positive (1e-4 to 1e-3), alpha 0.05-0.4. At scale 200 the peak shifts right and the decline is much smaller.
* Pool size at the knee is about NCPU to 3 x NCPU, nowhere near the hundreds of connections an application server might open.

**Break it.** Exceed the connection limit and watch the failure shape: `PGB -S -c 250 -j 4 -T 10`. With `max_connections=200` in the stack you should see `FATAL: sorry, too many clients already` for the surplus clients. Then place a deliberate lock convoy: in one `psql` session run `BEGIN; UPDATE pgbench_branches SET bbalance = bbalance + 1 WHERE bid = 1;` and leave it open, while a read-write pgbench at N = 16 runs for 20 s (`PGB -c 16 -j 4 -T 20 -P 5`); watch tps collapse to a fraction as sessions queue on that row, inspect with `SELECT pid, wait_event_type, wait_event, state, left(query, 60) FROM pg_stat_activity WHERE state <> 'idle';` and then `ROLLBACK;` in the first session.

**Reflection.**

1. Which of alpha and beta would you attack to move the peak, and how (shard the hot row, shorten transactions, fewer connections)?
2. Why does a connection pooler help *throughput* here, not just memory?
3. What is the danger of fitting USL to fewer than six distinct N values?

**Cleanup.** `rm -f usl_*.csv; docker compose -f infra/compose/postgres.yml down -v`.

---

## Lab 10: Spike, recovery and drain time

**Goal.** Measure how long a backlog takes to drain after a burst at different base utilizations, predict it with T * rho / (1 - rho)-style arithmetic, and show that a bounded queue turns long recovery into fast recovery plus errors.

**Prerequisites.** Section 0. Backend from lab 4 (capacity 400 req/s).

**Setup.**

```sh
sdm backend --port 9000 --name solo &
sdm util wait-http http://localhost:9000/health --timeout 30s
cfg 9000 '{"latency_ms":{"dist":"exp","mean":20},"max_concurrent":8,"queue_len":100000}'
```

**Spike profile.** Base rate B for 20 s, a 10 s plateau at 800 req/s (200% of capacity) with 1 s ramps, then back to B and hold until recovery. `--rps-profile "0s:B,20s:B,21s:800,31s:800,32s:B,200s:B"`.

**Predictions (write down first).** Surplus during the spike is (800 - 400) * 10 s plus the two ramp triangles, about 4,300 requests. Drain rate after the spike is capacity - B:

| Base B | rho | Drain rate (req/s) | Predicted time to drain after t = 32 s |
|---|---|---|---|
| 200 | 0.5 | 200 | 4,300 / 200 = about 21 s |
| 360 | 0.9 | 40 | 4,300 / 40 = about 107 s |

**Tasks.**

1. *Run A (B = 200)* and *run B (B = 360)*, each as:

   ```sh
   sdm load http --url http://localhost:9000/ --rps-profile "0s:360,20s:360,21s:800,31s:800,32s:360,200s:360" --duration 200s --concurrency 20000 --timeout 300s --report json --out spike_b360.jsonl > spike_b360.json
   sdm util tail-lat --window 1s < spike_b360.jsonl > spike_b360_win.txt
   ```

   (Wait 2 minutes between runs so the backlog from the previous run is gone: confirm `stats 9000` shows `queue_depth` 0.)
2. Define recovery time as the first second after t = 32 s from which the 1-second p99 is within 2x of the pre-spike p99 for 5 consecutive windows. Compute it for both runs from the per-second output.
3. *Run C (bounded).* Set `cfg 9000 '{"queue_len":200}'` (maximum wait 200 * 20 / 8 = 500 ms) and repeat B = 360. Measure recovery time, the 503 count and the 2xx p99 during the spike.
4. Compare the three drain times with the predictions, and compute the actual backlog from `queue_depth` samples at t = 32 s (`stats 9000` at 1 Hz in the background).

**What to measure.** Peak `queue_depth`, per-second p99 and p50, 503 count, recovery time (s), total requests sent.

**Expected observations (drain times hardware-dependent; ratio of A to B is not).**

* Run A recovers about 15-35 s after the spike ends; run B takes 80-160 s (about 5x longer, as the drain-rate ratio 200/40 predicts). Peak latency in both runs is on the order of the backlog divided by 400 req/s: about 10-11 s at the end of the plateau.
* Run C: peak queue depth stays near 200, p99 of 2xx stays under about 1 s, 503s about 45-50% of requests during the 10 s plateau, and recovery within 1-3 s of the spike ending.
* The drain-time formula T * rho / (1 - rho) for a *stall of length T at lambda* (lesson 13) gives, for a 10 s stall at rho 0.9, 90 s: confirm that this is the same arithmetic with backlog = lambda * T.

**Break it.** Add a second burst during run B's recovery (at t = 80 s a 10 s plateau at 600 req/s) and show that the backlogs add and the recovery time stretches by about (extra backlog / 40). Explain why a system running at 90% utilization is exposed to cascading incidents.

**Reflection.**

1. Why does the same spike do 5x more damage at rho = 0.9 than at 0.5?
2. When is it right to trade the long recovery for 503s? Which user-facing requests should never queue deeply?
3. What does this imply for autoscaler lag in lab 11?

**Cleanup.** `pkill -f 'sdm backend'; rm -f spike_*`.

---

## Lab 11: Fleet headroom, balancing and an autoscaling threshold

**Goal.** Run a four-instance fleet behind HAProxy, check the N+1 arithmetic by killing an instance, compare balancing algorithms, and validate an autoscaling threshold derived from the lesson's formula.

**Prerequisites.** Section 0. Docker. 4 backends + HAProxy need under 1 GB.

**Setup.**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
sdm util wait-http http://localhost:8080/health --timeout 60s
FLEET='{"latency_ms":{"dist":"exp","mean":20},"max_concurrent":8,"queue_len":64}'
for p in 9101 9102 9103 9104; do cfg $p "$FLEET"; done
curl -s localhost:8080/ ; echo        # X-Backend header shows which instance answered
```

Each instance has capacity 8 / 0.020 = 400 req/s; the fleet 1,600 req/s. Backends keep their runtime config only while the container lives; **after any `docker start` of a backend, re-apply `cfg`**.

**Tasks.**

1. *Balancing algorithm.* At 1,200 req/s (rho 0.75) for 120 s each, compare `roundrobin` and `leastconn`:

   ```sh
   sdm load http --url http://localhost:8080/ --rps 1200 --duration 120s --warmup 10s --concurrency 4000 --timeout 2s --report json > rr.json
   HAPROXY_BALANCE=leastconn docker compose -f infra/compose/haproxy.yml up -d --force-recreate haproxy
   sdm util wait-http http://localhost:8080/health --timeout 60s
   sdm load http --url http://localhost:8080/ --rps 1200 --duration 120s --warmup 10s --concurrency 4000 --timeout 2s --report json > lc.json
   ```

   Then slow one backend with `cfg 9104 '{"latency_ms":{"dist":"exp","mean":40}}'` (capacity 200 req/s) and repeat both algorithms. Predict which algorithm degrades more.
2. *N+1.* With roundrobin at 960 req/s (rho 0.6 per instance), run 150 s and `docker stop sdm-backend4` at t = 50 s. Predicted per-instance rho after the loss: 0.6 * 4/3 = 0.80. Predict the p99 from the M/M/8 table (about 93 ms before, about 103 ms after) and the error window while HAProxy notices the dead server (health check `inter 2s fall 3` means about 6 s; `option redispatch` and `retries 2` in the config soften it). Restart the instance and re-apply the config after.
3. *Loss at a hotter load.* At 1,300 req/s with three instances, rho = 1,300 / 1,200 = 1.08: predict about 7.7% rejected (1 - 1/1.08) and unbounded growth of queueing until the 64-deep queues fill.
4. *Autoscaling threshold.* Run with three instances (stop backend4). Offered load ramps linearly from 480 to 1,300 req/s over 100 s: `--rps-profile "0s:480,100s:1300,160s:1300"`. The scaler is a shell loop you write: every 1 s read `in_flight` from the three backends' stats, compute rho_hat = sum(in_flight) / (3 * 8); when rho_hat > T, wait L = 20 s (simulated provisioning lag), then `docker start sdm-backend4`, wait for health, re-apply the fleet config. Derive T from the formula: the knee rho_k is where p99 reaches the 150 ms SLO (about 0.9 in the M/M/8 table); rho(t) = (480 + 8.2 t) / 1,200; added capacity must be live (lag L plus about 4 s of health-check rise) before rho(t) reaches rho_k:

   rho_k = 0.9 is reached at t = (1,080 - 480) / 8.2 = 73 s. So the scale-out trigger must fire by t = 73 - 24 = 49 s, i.e. T <= (480 + 8.2 * 49) / 1,200 = 0.73.

   Run for T = 0.5, 0.65 and 0.8 (re-stop backend4 between runs and wait 60 s for the queues to drain). Count seconds with 1-second p99 above 150 ms (from `sdm util tail-lat --window 1s`) and 503s.

**What to measure.** p50/p99/p999 and error counts (503, timeouts) for each run; per-second p99 timeline around the stop/start events; HAProxy stats (`http://localhost:8404/stats`) for per-server session counts and health transitions; SLO-violation seconds per threshold.

**Expected observations (hardware-dependent).**

* Task 1: at rho 0.75 with 4 instances the two algorithms are within 10% on p99 (each instance is an 8-server pool, which already pools well). With one slow instance leastconn keeps p99 lower by a clear margin (round robin keeps sending 25% of traffic = 300 req/s to a 200 req/s instance: that instance is at rho 1.5 and rejects or queues, tail latency near the queue bound; leastconn shifts load away because the slow instance holds connections longer).
* Task 2: p99 changes from about 95-110 ms to about 105-125 ms (the pool is big, so rising from rho 0.6 to 0.8 costs only about 10-20%); a short burst of errors or retries for 2-8 s near the stop time; mean per-instance rps rises from 240 to 320 (check in the HAProxy stats). A 2-instance version of this experiment (stop two) would instead push rho to 1.2.
* Task 3: about 7% 503s plus timeouts, queues pinned at their bound, p99 at several hundred ms (bounded by queue length) rather than seconds.
* Task 4: T = 0.5 and 0.65 give 0-3 violating seconds (any are from the Poisson noise); T = 0.8 gives 5-15 violating seconds right after t = 55-80 s and visibly more 503s. If your measured lag is longer than 24 s the safe T shrinks accordingly: recompute with the measured L and compare.

**Break it.** Create autoscaler flapping: set the scale-*in* rule to "remove an instance when rho_hat < 0.55" with no stabilization window, run a sinusoidal-ish load (`--rps-profile "0s:600,30s:1100,60s:600,90s:1100,120s:600"`) with a 20 s lag for adding and an immediate stop for removing, and count the number of start/stop cycles and the SLO-violation seconds. Add a 120 s scale-in stabilization window and recount. Explain the asymmetry (scale out fast, in slowly).

**Reflection.**

1. Why is a small fleet (2-3 instances) forced to run cold even though each instance is a large pool?
2. Which metric would you scale on (rps per instance, in_flight per instance, CPU, latency) for this service, and why is latency the worst of them?
3. What does the lag L represent in a real platform, and which terms of it can you shrink?

**Cleanup.**

```sh
docker compose -f infra/compose/haproxy.yml down -v
rm -f rr.json lc.json
```

---

## Tool requests

Capabilities that would have made these labs tighter. They are not used above; the labs emulate them as stated.

1. IMPLEMENTED: `sdm load http --retries N --retry-on 503,timeout`: client-side retries counted as separate attempts (lab 5 break-it needs a hand-written client).
2. `sdm load http --mode closed --workers N --think-time D`: a closed-loop mode, so coordinated omission (lab 6) can be demonstrated without a hand-written client.
3. `sdm load http --out-format raw`: one line per request (`intended_ts, start_ts, end_ts, status`), so percentiles by status and per-device histograms can be computed offline.
4. `sdm sim queue --arrival-dist exp|const|batch:K|mmpp:...` for bursty arrivals (Kingman c_a^2 term, lab 2 break-it), and `--service-mix "p:dist,p:dist"` for class mixtures (lab 3 break-it).
5. `sdm backend` admin: `fail_mode: freeze_for:DUR` (a true server stall with a FIFO backlog, instead of the proxy latency approximation in lab 6) and a Prometheus text endpoint `GET /metrics` with `in_flight`, `queue_depth`, `rejected`, a service-time histogram (for lab 11 autoscaling and `observability.yml`).
6. `sdm util tail-lat --by status` to split per-window percentiles by status class (lab 7).
7. A `--seed` for `sdm load` path selection (`--path-file`) so request mixes are bit-reproducible.
