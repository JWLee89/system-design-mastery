# Module 02 project: capacity plan and load-test report for a service behind `sdm backend`

Duration: 6-8 sessions of 2-3 hours (days 7-8 of the module plan plus overflow). Language: **any**. You may write helper scripts and a thin service in whatever you like; nothing here requires a particular language or framework. The system under test is `sdm backend` (alone, or behind HAProxy), observed purely through HTTP, `sdm` CLI output, files and SQL.

---

## 1. Scenario

You are the owner of a service that your company will launch in six months. Product has given you a traffic forecast; the platform team gives you a fleet of identical instances and an autoscaler that you configure with one threshold. Leadership wants a one-page answer to four questions and a report that justifies it:

1. How much traffic can **one instance** carry while meeting the published SLOs (X_slo), and where is its knee?
2. How many instances do we need at the forecast peak, with headroom for one instance failure, a deploy, and growth?
3. What happens beyond that: at 150% and 300% of the planned load, does the service shed load gracefully or collapse?
4. At what utilization signal should the autoscaler add capacity, given a measured provisioning lag?

You pick the service. It is modelled by `sdm backend` configured to look like it: you choose request classes (what mix of cheap and expensive requests), the concurrency limit and the queue length. The point of the project is not the service; it is the **method**: hypothesis, valid measurement, model, plan, validation, and an honest write-up.

### 1.1 Service card (you fill this in at milestone M0)

| Field | Rule | Reference example ("catalog read") |
|---|---|---|
| Name and purpose | one line | `GET` product page data |
| Request classes | at least 2; mean service time between 10 ms and 100 ms; squared coefficient of variation c_s^2 of service time at least 2 | light 85% (`/work?ms=10`), medium 14% (`/work?ms=40`), heavy 1% (`/work?ms=300`): mean 17.1 ms, c_s^2 about 3.1 |
| Instance concurrency | `max_concurrent` (workers per instance) | 8 |
| Queue | `queue_len` per instance (you must justify it in R9) | start with 32, then choose |
| Client timeout | the timeout your callers use | 1 s |
| Forecast | peak is stated as a multiple of measured X_slo (see R10) | 1.5-2.1 times X_slo(1) |
| Growth | forecast growth over the planning horizon | 20% |
| Ramp (autoscaling) | fastest realistic ramp of the peak | 0 to peak in 3 minutes |

The path file for the reference card has 100 lines (85 times `/work?ms=10`, 14 times `/work?ms=40`, once `/work?ms=300`); `sdm load http --path-file` picks lines uniformly so the mix is exact in expectation. Check with `curl` that `sdm backend` applies `max_concurrent` to `/work` requests; if it does not, note the deviation and use `/` with `latency_ms.dist = bimodal` instead (and report that under Tool requests in your design doc appendix).

---

## 2. Requirements

Numbered and testable. "Evidence" means a file in your repository that a reviewer can open.

| ID | Requirement | Evidence / test |
|---|---|---|
| R1 | The service card is complete, committed before any measurement. | `service-card.md` committed; git history shows it precedes the result files |
| R2 | Before each test type (baseline, breakpoint, overload, fleet, autoscaling, spike, soak) a written hypothesis with a numeric prediction exists and is committed before the run. | `hypotheses.md`, one section per test, each with number, unit and "falsified if ..." |
| R3 | Every reported run passes the validity rule: `dropped_client` is 0, achieved_rps within 2% of target, generator below 50% of one core. | acceptance test A1 on every `*.json` report |
| R4 | A baseline at low load (at most 10% of predicted capacity, at least 60 s after a 10 s warm-up) gives mean and p99 service time per request class and overall. Published SLOs are fixed after the baseline and never edited afterwards. | `baseline.md`; SLO section of the design doc; A1 |
| R5 | The SLOs are: (SLO-1) p99 latency at the load balancer <= L ms, where L is 1.5 times the baseline p99 rounded up to the next 10 ms; (SLO-2) error rate (non-2xx plus timeouts) <= 0.1%; (SLO-3) after a 3x spike of 30 s, p99 back within SLO-1 within 60 s. | SLO table in design doc section 2.3 |
| R6 | A single-instance **breakpoint test** (step ramp) covers at least 8 steps from 20% to 120% of saturation capacity, 60 s per step plus 10 s warm-up, 3 repeats for every step at or above 60% of capacity, 10 s idle between steps. Results are in a CSV and a Postgres table. | `steps.csv`; `steps` table; A4 |
| R7 | X_slo(1) (the highest step meeting all SLOs, before the first failing step) is computed **by SQL** and matches the number in the report. | A4 |
| R8 | **Knee-point analysis**: two knees are reported with explicit definitions: the SLO knee (X_slo) and the saturation knee (the first step at which `queue_depth` is above 0 in more than 10% of 1 Hz samples). Both are compared with the model: predicted X_sat = max_concurrent / mean service time, and a simulated or Erlang C curve for the same mix (use `sdm sim queue` with `--service-dist lognormal:SIGMA` choosing SIGMA so c_s^2 matches). A comparison table lists predicted and measured p50 and p99 at 5 utilizations. If predicted and measured X_slo differ by more than 15%, the report explains the gap. | design doc 3 and 9 |
| R9 | **Overload behaviour**: at 150% and 300% of X_slo(1) the instance sheds load. Choose `queue_len` so the maximum queueing wait (queue_len * mean service time / max_concurrent) is at most 25% of L, justify it, and show that 503 fraction is within 7 points of 1 - X_sat / offered and goodput stays at least 90% of X_sat. | A5; design doc 8.1 |
| R10 | **Fleet sizing**: a formula with every term explicit and a number for N, given a forecast peak P = k * X_slo(1) with k chosen in [1.5, 2.1] and 20% growth: N_load = ceil(P * 1.2 / (0.85 * X_slo(1))), plus 1 for redundancy. The resulting N must be at most 4 (the HAProxy stack), else lower k. | design doc 9; A2 |
| R11 | **Fleet validation** with the planned N behind HAProxy at planned peak P (not the grown peak) for 10 minutes: all SLOs hold. Then with one instance stopped (after 15 s of settling): all SLOs still hold at P * 1.0. | A2, A3 |
| R12 | **Autoscaling threshold**: the metric (in_flight per instance divided by `max_concurrent`) and a recommended scale-out threshold T derived from T <= rho_knee / (1 + g * L), where g is the relative growth of offered load per minute near the trigger point and L is the **measured** lag (decision to first 2xx from the new instance, in minutes). | `autoscale.md`; A7 |
| R13 | **Autoscaling validation**: start with 2 instances running, ramp offered load from 1.0 to 2.6 times X_slo(1) over 3 minutes (the load crosses the 2-instance SLO capacity of 2.0 times X_slo(1) at about t = 112 s, so one scale-out is required), with a scaler script (any language) implementing your threshold. SLO-violating seconds (1 s p99 > L) are at most 5 with T, and at least 10 with a threshold 0.15 higher than T. | A7 |
| R14 | **Spike and recovery**: a 3x spike of 30 s from 50% of X_slo(1) on one instance; measured drain time is within 30% of the predicted (backlog / (capacity - base rate)) for the unbounded-queue variant, and the bounded variant (your chosen queue_len) recovers to SLO-1 within SLO-3. | `spike.md`; design doc 8.1 |
| R15 | **Soak**: two consecutive 15-minute runs at 70% of X_slo(1) show no trend: p99 differs by at most 10% between runs, achieved_rps by at most 2%, and `in_flight` samples show no upward drift. | A8 |
| R16 | **Reproducibility**: one `run-all.sh` regenerates every result file from scratch given a clean machine with Docker and the built `sdm`; seeds and all parameters are in the script or a config file; three repeats of the X_slo step give p99 within a factor of 1.25 (max/min). | A6 |
| R17 | A design document follows `templates/design-doc.md` headings exactly (section 4 below), with every number traceable to a command, seed and result file. | A9 plus review |

---

## 3. Load profile (the `sdm` commands)

All commands assume the lab helpers (`cfg`, `stats`, `summ`) from `labs.md` section 0 and `export PATH="$PWD/tools/target/release:$PATH"`. Variables: `RPS`, `DUR`, `URL`. Seeds: every `sdm gen` and `sdm sim` command uses `--seed 202` (record it).

**Single instance (M2-M4, M7).**

```sh
sdm backend --port 9000 --name inst1 &
sdm util wait-http http://localhost:9000/health --timeout 30s
cfg 9000 '{"max_concurrent":8,"queue_len":32}'

# path file: the request mix (reference card)
{ yes '/work?ms=10' | head -n 85; yes '/work?ms=40' | head -n 14; echo '/work?ms=300'; } > paths.txt

# baseline: low load, long enough for tail samples (about 20 req/s x 120 s = 2,400 samples)
sdm load http --url http://localhost:9000 --path-file paths.txt --rps 20 --duration 130s --warmup 10s --concurrency 500 --timeout 1s --report json > baseline.json

# breakpoint: one run per step (60 s + 10 s warm-up), steps as % of predicted saturation capacity
sdm load http --url http://localhost:9000 --path-file paths.txt --rps $RPS --duration 70s --warmup 10s --concurrency 2000 --timeout 1s --report json > step_${RPS}_${REP}.json

# server-side samples at 1 Hz during every step (queue depth is the saturation signal)
while sleep 1; do curl -fsS http://localhost:9000/__admin/stats; echo; done > stats_${RPS}_${REP}.jsonl &

# per-second tail
sdm load http ... --report json --out run.jsonl > run.json ; sdm util tail-lat --window 1s < run.jsonl
```

**Overload (M4).**

```sh
# 150% and 300% of X_slo(1), 90 s each; compare the 503 fraction with 1 - X_sat/offered
sdm load http --url http://localhost:9000 --path-file paths.txt --rps $((X_SLO*3/2)) --duration 100s --warmup 10s --concurrency 5000 --timeout 1s --report json > over150.json
sdm load http --url http://localhost:9000 --path-file paths.txt --rps $((X_SLO*3))   --duration 100s --warmup 10s --concurrency 5000 --timeout 1s --report json > over300.json
```

**Fleet (M5-M6).**

```sh
docker compose -f infra/compose/haproxy.yml up -d --build
sdm util wait-http http://localhost:8080/health --timeout 60s
for p in 9101 9102 9103 9104; do cfg $p '{"max_concurrent":8,"queue_len":32}'; done
# planned peak, 10 minutes (the SLO test)
sdm load http --url http://localhost:8080 --path-file paths.txt --rps $PEAK --duration 610s --warmup 10s --concurrency 5000 --timeout 1s --report json > peak.json
# autoscaling ramp: 1.0x -> 2.6x X_slo(1) in 3 minutes (start with backend3 and backend4 stopped), hold 1 minute
sdm load http --url http://localhost:8080 --path-file paths.txt --rps-profile "0s:$X_SLO,180s:$((X_SLO*26/10)),240s:$((X_SLO*26/10))" --duration 240s --concurrency 5000 --timeout 1s --report json --out ramp.jsonl > ramp.json
# spike: 3x for 30 s on one instance from 50% of X_slo
sdm load http --url http://localhost:9000 --path-file paths.txt --rps-profile "0s:$((X_SLO/2)),30s:$((X_SLO/2)),31s:$((X_SLO*3/2)),61s:$((X_SLO*3/2)),62s:$((X_SLO/2)),400s:$((X_SLO/2))" --duration 400s --concurrency 20000 --timeout 300s --report json --out spike.jsonl > spike.json
# soak: two runs of 15 minutes at 70% of X_slo(1); run the 1 Hz stats sampler into stats_soak.jsonl alongside
for i in 1 2; do sdm load http --url http://localhost:9000 --path-file paths.txt --rps $((X_SLO*7/10)) --duration 910s --warmup 10s --concurrency 2000 --timeout 1s --report json > soak$i.json; done
```

Data volume: the project generates tens of thousands of requests, not rows, but you also load the results into Postgres. If you take the stretch goal "replay a production-shaped trace" (below) use `sdm gen trace --kind catalog --rate-per-sec 500 --duration 30m --seed 202 --out trace.csv` (about 900,000 rows) for the quick path and `--duration 12h` (about 21.6 million rows) for the full path.

---

## 4. SLOs (template: fix numbers after the baseline, R4)

| SLO | Indicator | Target | Window |
|---|---|---|---|
| SLO-1 latency | p99 of request latency at the load balancer (client-observed, from intended send time) | <= L ms, L = ceil10(1.5 * baseline_p99) | every steady 10-minute test |
| SLO-2 errors | (sent - ok_2xx) / sent, which includes 503s, timeouts, resets | <= 0.1% | every steady 10-minute test |
| SLO-3 recovery | time from the end of a 3x, 30 s spike until 1 s p99 is below L for 5 consecutive windows | <= 60 s | spike test |

Note on SLO-2 under overload: 503s are errors by definition; the overload tests (R9) are stress tests, and are judged by *graceful degradation* criteria (bounded latency, goodput at capacity), not by SLO-2.

---

## 5. Milestones

| # | Session | Milestone | Done when |
|---|---|---|---|
| M0 | 1 | Service card, hypotheses file started, repository skeleton | R1; `service-card.md` and `hypotheses.md` committed; `sdm` built; reference card validated with one `curl` per class |
| M1 | 1 | Measurement harness and validity rule | `validity.sh` (A1) rejects a deliberately invalid run (`--concurrency 4` at 500 req/s) and accepts a valid one; stats sampler writes 1 Hz JSON lines |
| M2 | 2 | Baseline and SLOs published | R4 and R5: `baseline.md` with per-class service time, SLO table frozen in git |
| M3 | 2-3 | Single-instance breakpoint test, knee analysis | R6, R7, R8 (first half): `steps.csv`, SQL X_slo, A4 green, model comparison table drafted |
| M4 | 3-4 | Overload and queue sizing | R9: A5 green at 150% and 300%; `queue_len` justified numerically |
| M5 | 4-5 | Fleet plan and validation | R10, R11: fleet size derived, A2 and A3 green |
| M6 | 5-6 | Autoscaling threshold, spike and recovery | R12, R13, R14: `autoscale.md`, A7 green, spike table |
| M7 | 6-7 | Soak and reproducibility | R15, R16: A8 green; `run-all.sh` reproduces results on a clean checkout, A6 green |
| M8 | 7-8 | Report and design doc | R17, A9 green; every number in the doc traceable; self-review with `templates/review-checklist.md` |

---

## 6. Acceptance tests

Scripts the learner can run. Variables not defined here come from `results.env` (written by `run-all.sh`): `L_MS` (the frozen p99 SLO), `X_SLO`, `X_SAT`, `PEAK`. `jq` is used to read JSON reports. The report field names are those in `tools/CONTRACT.md`; if your build nests them differently, adjust the jq filters once. All scripts are `bash`, `set -euo pipefail`.

**A1. `validity.sh REPORT.json TARGET_RPS`** (R3)

```bash
#!/usr/bin/env bash
set -euo pipefail
rep=$1; target=$2
jq -e --argjson t "$target" '
  def abs: if . < 0 then -. else . end;
  .dropped_client == 0 and ((.achieved_rps - $t) | abs) / $t <= 0.02' "$rep" >/dev/null \
  || { echo "INVALID RUN: $rep (dropped_client != 0 or achieved_rps off target by > 2%)"; exit 1; }
echo "valid: $rep"
```

Also check the generator's CPU: while a run is going, `ps -o %cpu= -p "$(pgrep -f 'sdm load' | head -1)"` must stay under 50 (document the value in the report).

**A2. `slo_at_peak.sh`** (R11, first half): the planned peak behind HAProxy.

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
sdm load http --url http://localhost:8080 --path-file paths.txt --rps "$PEAK" --duration 610s --warmup 10s \
  --concurrency 5000 --timeout 1s --report json > peak.json
./validity.sh peak.json "$PEAK"
jq -e --argjson l "$L_MS" '.latency_ms.p99 <= $l and ((.sent - .ok_2xx) / .sent) <= 0.001' peak.json >/dev/null \
  && echo "PASS SLO-1 and SLO-2 at planned peak" || { echo "FAIL"; jq '{p99: .latency_ms.p99, sent, ok_2xx, status_counts}' peak.json; exit 1; }
```

**A3. `n_minus_1.sh`** (R11, second half)

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
docker stop sdm-backend4 >/dev/null
sleep 15                                   # HAProxy health check: fall 3 x inter 2 s = 6 s, plus margin
sdm load http --url http://localhost:8080 --path-file paths.txt --rps "$PEAK" --duration 310s --warmup 10s \
  --concurrency 5000 --timeout 1s --report json > n1.json
docker start sdm-backend4 >/dev/null
sdm util wait-http http://localhost:9104/health --timeout 30s
curl -fsS -X POST localhost:9104/__admin/config -H 'Content-Type: application/json' -d '{"max_concurrent":8,"queue_len":32}' >/dev/null
./validity.sh n1.json "$PEAK"
jq -e --argjson l "$L_MS" '.latency_ms.p99 <= $l and ((.sent - .ok_2xx) / .sent) <= 0.001' n1.json >/dev/null \
  && echo "PASS N-1" || { echo "FAIL N-1"; exit 1; }
```

(The test for the transient *during* failure detection is a separate observation: stop an instance at t = 20 s of a 90 s run and report the number of errors in the 10 s around the stop; the design doc must contain this number and an explanation using the HAProxy health-check parameters.)

**A4. `knee_sql.sh`** (R6, R7): X_slo by SQL must equal the reported number.

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app app -At"
$PSQL -c "DROP TABLE IF EXISTS steps; CREATE TABLE steps (target_rps int, rep int, achieved_rps numeric, p50_ms numeric, p99_ms numeric, ok_2xx bigint, sent bigint, rej_503 bigint, dropped_client bigint);" >/dev/null
$PSQL -c "\copy steps from stdin csv header" < steps.csv >/dev/null
x=$($PSQL -c "
WITH per_step AS (
  SELECT target_rps,
         count(*) AS reps,
         (percentile_cont(0.5) WITHIN GROUP (ORDER BY p99_ms))::numeric AS p99_ms,
         sum(sent - ok_2xx)::numeric / sum(sent) AS err_frac,
         max(dropped_client) AS dropped
  FROM steps GROUP BY target_rps),
first_bad AS (
  SELECT min(target_rps) AS r FROM per_step WHERE p99_ms > $L_MS OR err_frac > 0.001 OR dropped > 0)
SELECT max(p.target_rps) FROM per_step p, first_bad f WHERE p.target_rps < coalesce(f.r, 2147483647);")
echo "SQL X_slo = $x ; reported X_SLO = $X_SLO"
[ "$x" = "$X_SLO" ] && echo PASS || { echo FAIL; exit 1; }
```

`steps.csv` header: `target_rps,rep,achieved_rps,p50_ms,p99_ms,ok_2xx,sent,rej_503,dropped_client`. Count of distinct steps must be at least 8 and the repeat rule from R6 is checked with `SELECT target_rps, count(*) FROM steps GROUP BY 1 HAVING count(*) < 3 AND target_rps >= 0.6 * $X_SAT;` returning no rows.

**A5. `overload.sh MULT`** (R9): MULT is 1.5 or 3.

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
mult=$1
offered=$(awk -v x="$X_SLO" -v m="$mult" 'BEGIN{printf "%d", x*m}')
sdm load http --url http://localhost:9000 --path-file paths.txt --rps "$offered" --duration 100s --warmup 10s \
  --concurrency 5000 --timeout 1s --report json > "over_${mult}.json"
./validity.sh "over_${mult}.json" "$offered"
jq -e --argjson off "$offered" --argjson sat "$X_SAT" --argjson l "$L_MS" '
  def abs: if . < 0 then -. else . end;
  ((.status_counts["503"] // 0) / .sent) as $rej
  | (1 - $sat / $off) as $pred
  | (($rej - $pred) | abs) <= 0.07
    and (.ok_2xx / 90) >= 0.9 * $sat
    and .latency_ms.p99 <= 1.5 * $l' "over_${mult}.json" >/dev/null \
  && echo "PASS graceful overload at ${mult}x" || { echo "FAIL"; jq '{status_counts, ok_2xx, p99: .latency_ms.p99}' "over_${mult}.json"; exit 1; }
```

(The `ok_2xx / 90` goodput uses the 90 s of measured time after the warm-up. Note that the report's latency percentiles mix fast 503s with 2xx; list "percentiles split by status" under Tool requests and mention in the design doc that the p99 here is optimistic.)

**A6. `repro.sh`** (R16)

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
for i in 1 2 3; do
  sdm load http --url http://localhost:9000 --path-file paths.txt --rps "$X_SLO" --duration 70s --warmup 10s \
    --concurrency 2000 --timeout 1s --report json > "repro_$i.json"
  ./validity.sh "repro_$i.json" "$X_SLO"
  sleep 15
done
jq -s -e '(map(.latency_ms.p99) | (max / min)) <= 1.25' repro_1.json repro_2.json repro_3.json >/dev/null \
  && echo "PASS reproducible within 25%" || { echo "FAIL: p99 spread above 25%"; exit 1; }
```

**A7. `autoscale_check.sh T`** (R12, R13): runs the ramp with your scaler script `./scaler.sh T` (spec: if it needs an instance that is stopped it starts it; samples `in_flight` from each running backend's `/__admin/stats` every 1 s, computes rho_hat = sum(in_flight) / (running_instances * max_concurrent), and when rho_hat > T for 3 consecutive seconds it starts the next instance, waits for `/health`, and re-applies the backend config).

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
T=$1
docker stop sdm-backend3 sdm-backend4 >/dev/null 2>&1 || true; sleep 15     # start with 2 instances
./scaler.sh "$T" &  scaler=$!
sdm load http --url http://localhost:8080 --path-file paths.txt \
  --rps-profile "0s:$X_SLO,180s:$((X_SLO*26/10)),240s:$((X_SLO*26/10))" --duration 240s \
  --concurrency 5000 --timeout 1s --report json --out ramp_$T.jsonl > ramp_$T.json
kill $scaler 2>/dev/null || true
for b in 3 4; do docker start sdm-backend$b >/dev/null 2>&1 || true; sdm util wait-http http://localhost:910$b/health --timeout 30s; curl -fsS -X POST localhost:910$b/__admin/config -H 'Content-Type: application/json' -d '{"max_concurrent":8,"queue_len":32}' >/dev/null; done
# Violating seconds: 1-second windows whose p99 exceeds L. Column of p99 in tail-lat output: set P99_COL after `sdm util tail-lat --help`.
viol=$(sdm util tail-lat --window 1s < ramp_$T.jsonl | awk -v l="$L_MS" -v c="${P99_COL:?set P99_COL}" '$c+0 > l {n++} END {print n+0}')
echo "T=$T violating_seconds=$viol"
echo "$viol" > viol_$T.txt
```

Pass condition for the report: `viol_<T>.txt` is at most 5 for the recommended T and at least 10 for T + 0.15 (check with `test "$(cat viol_0.65.txt)" -le 5`, adjusting names).

**A8. `soak_check.sh`** (R15)

```bash
#!/usr/bin/env bash
set -euo pipefail
source results.env
for i in 1 2; do ./validity.sh soak$i.json $((X_SLO*7/10)); done
jq -s -e '
  def abs: if . < 0 then -. else . end;
  ((.[0].latency_ms.p99 - .[1].latency_ms.p99) | abs) / .[0].latency_ms.p99 <= 0.10
  and ((.[0].achieved_rps - .[1].achieved_rps) | abs) / .[0].achieved_rps <= 0.02' soak1.json soak2.json >/dev/null \
  && echo "PASS no trend" || { echo "FAIL soak drift"; exit 1; }
# in_flight drift: mean of last 100 samples within 10% of first 100 samples (stats_soak.jsonl is the 1 Hz sampler output)
awk 'NR<=100 {a+=$1; na++} {all[NR]=$1} END {for(i=NR-99;i<=NR;i++) b+=all[i]; if (na==0 || a==0) exit 1; d=(b/100-a/na)/(a/na); if (d<0) d=-d; exit (d>0.10)}' <(jq -r .in_flight stats_soak.jsonl) \
  && echo "PASS in_flight flat" || { echo "FAIL in_flight drift"; exit 1; }
```

**A9. `doc_lint.sh`** (R17)

```bash
#!/usr/bin/env bash
set -euo pipefail
doc=${1:-design.md}
for h in "## 1. Summary" "## 2. Requirements" "## 3. Estimation" "## 4. API" "## 5. Data model" "## 6. Architecture" \
         "## 7. Trade-offs considered" "## 8. Failure analysis" "## 9. Capacity plan" "## 10. Rollout" "## 11. Open questions"; do
  grep -q "^$h" "$doc" || { echo "missing heading: $h"; exit 1; }
done
grep -c 'sdm ' "$doc" | awk '{ if ($1 < 10) { print "fewer than 10 sdm command references; evidence thin"; exit 1 } }'
echo "PASS structure"
```

---

## 7. Stretch goals

1. **Production-shaped trace.** Replay `sdm gen trace --kind catalog --rate-per-sec 500 --duration 30m --seed 202` with `sdm load http --trace trace.csv`, compare diurnal-free replay with the constant-rate result, and explain any difference in p99.
2. **Retry amplification.** Add a client wrapper with 2 retries on 503 and timeout; show offered-load amplification at 150% of X_slo and compute the retry budget (for example 10%) that keeps the system from a metastable state.
3. **Two-tier bottleneck.** Put a second `sdm backend` behind the first as a dependency (your thin service calls it) with `max_concurrent` 4; show that adding instances of the front tier does not raise X_slo (forced-flow law), and predict the dependency's saturation point from service demand.
4. **Real database.** Replace the dependency with Postgres (`infra/compose/postgres.yml`), use `pgbench` to size the connection pool by Little's law (pool size = rps * connection hold time / target pool utilization), and show the pool exhaustion signature when the pool is one too small.
5. **Hedging for the tail.** Hedge the heavy request class only, at its measured p95; report p99 change and extra load.
6. **Cost model.** Price an instance at an assumed $/hour (state it), compare the cost of running at rho 0.5, 0.7 and 0.85 including N+1, and recommend one.
7. **Observability.** Start `infra/compose/observability.yml`, build RED panels from HAProxy metrics (port 8404), and screenshot the knee crossing during the ramp.
8. **Capacity model as code.** A 30-line program (any language) that takes `(S distribution, c, SLO)` and returns X_slo by simulation; compare with the measured value.

---

## 8. Deliverables

1. `service-card.md`, `hypotheses.md` (dated entries), `baseline.md`, `autoscale.md`, `spike.md`.
2. `results/` with raw `*.json`, `*.jsonl`, `steps.csv`, `stats_*.jsonl`, and `results.env`.
3. `scripts/`: `validity.sh`, `slo_at_peak.sh`, `n_minus_1.sh`, `knee_sql.sh`, `overload.sh`, `repro.sh`, `scaler.sh`, `autoscale_check.sh`, `soak_check.sh`, `doc_lint.sh`, `run-all.sh`.
4. **Design document** `design.md`, following `templates/design-doc.md` headings exactly:
   1. Summary: the answer to the four leadership questions in under 8 lines.
   2. Requirements: the service card (functional) and the SLO table (non-functional, copied from section 4).
   3. Estimation: traffic forecast, service demand per class, X_sat prediction, queueing prediction (Erlang C or `sdm sim queue`), fleet arithmetic.
   4. API: the service's endpoints, which classes they map to, which are safe to retry, and the `/health` and `/__admin/*` interfaces you used.
   5. Data model: "Not applicable" is acceptable if you chose a stateless service; otherwise the schema of the dependency. Always include the **results schema** (the `steps` table) and access patterns for analysis.
   6. Architecture: Mermaid diagram of client, generator, HAProxy, N instances, stats sampler, scaler; sequence diagram of the autoscaling loop with the lag marked.
   7. Trade-offs considered: at least three (for example: queue length versus 503 rate; roundrobin versus leastconn; N+1 versus N+2; scale-out threshold versus cost).
   8. Failure analysis: instance loss, slow instance, overload at 150% and 300%, retry storm (paper or tested), scaler failure; with the 8.1 overload and 8.2 notes.
   9. Capacity plan: the table from the template filled with measured numbers beside predictions, headroom terms (latency, redundancy, deploy, burst), growth projection at 3, 6 and 12 months, and the recommended autoscaling threshold with derivation.
   10. Rollout: how the plan is validated in production (canary at 1%, 25%, 100% with abort criteria taken from the SLOs), how X_slo is re-measured after code changes.
   11. Open questions: at least three honest ones (for example "does the real service-time distribution have the heavy class we assumed?").
   Appendix A: every experiment with command, seed, result file and conclusion.
5. A one-page **capacity summary** (the first page of the report): X_slo(1), knee(s), N, threshold T, and the overload behaviour.

---

## 9. Grading rubric

Score each criterion 1-4 and multiply by the weight. Total 100 (maximum 4.0 average). Pass is 70 or more with no criterion at level 1.

| Criterion (weight) | 1 Insufficient | 2 Developing | 3 Proficient | 4 Exemplary |
|---|---|---|---|---|
| Measurement validity (15) | Closed-loop or invalid runs reported (dropped_client nonzero, no warm-up) | Valid runs but single repeats, no generator-CPU check, spread unreported | All runs pass A1, 3 repeats near the knee, spread reported, generator CPU documented | Plus: the validity checks are automated gates in `run-all.sh`, a deliberate invalid run is kept as a documented counter-example, noise floor quantifies which differences are real |
| Model versus measurement (15) | No model, or model contradicted without comment | Model computed (X_sat = c/S) but not compared with the curve | Erlang C or `sdm sim queue` curve compared at 5 utilizations, gap explained when above 15% | Plus: c_s^2 estimated from the baseline and used, discrepancy at high rho traced to variance or run length, model used to predict a result before it was measured and the prediction recorded |
| Knee-point analysis (15) | Only a single "max rps" number | X_slo from eyeballing a chart | Two knees with explicit definitions, X_slo by SQL, matches report (A4), p99 growth factors tabulated | Plus: relation between X_slo and the saturation knee explained quantitatively and tied to the SLO percentile and c_s^2; sensitivity of X_slo to a +-20% SLO change shown |
| Overload and queue sizing (10) | Unbounded queue left, no overload test | Overload tested but queue length arbitrary | `queue_len` derived from 25% of L, 503 fraction within 7 points of 1 - X_sat/offered, goodput at least 90% of X_sat (A5) | Plus: unbounded variant run to show collapse time prediction (timeout * capacity / surplus) against measurement, and a LIFO or retry-budget discussion |
| Capacity plan arithmetic (15) | Number of instances asserted | Formula given with terms missing (no redundancy or growth) | R10 formula with every term, N+1 validated by A2 and A3, headroom table for four terms | Plus: sensitivity analysis (which assumption off by 3x changes N), cost comparison across target utilizations, failure-domain argument beyond a single instance |
| Autoscaling threshold (15) | A round number (for example 70% CPU) without derivation | Formula used with an assumed lag | Lag measured, T derived from rho_knee / (1 + g L), A7 shows at most 5 violating seconds, and a worse T violates at least 10 | Plus: scale-in rule with stabilization shown to stop flapping, behaviour for a spike faster than the lag analysed (what protects the service then) |
| Reproducibility and automation (10) | Manual steps, no seeds | Scripts exist but run-all is incomplete | One command regenerates all results, seeds recorded, A6 spread within 25% | Plus: the repo runs in CI-like fashion on a clean checkout, `results.env` is generated not hand-edited, and reviewers can re-run one milestone in under 10 minutes |
| Design document and communication (5) | Headings missing or numbers without source | Headings present, several numbers untraceable | All template headings, every number traceable to a command and seed, honest open questions | Plus: the one-page summary lets a skeptical reader decide in 3 minutes, trade-offs state what would make you revisit |
