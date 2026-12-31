# Module 00 project: estimate, design and validate one product

> Time: 5-7 sessions of 2-3 hours (the day-6 and day-7 slots of the module plus overflow). Language-agnostic: you
> produce documents, spreadsheets and shell-runnable checks. You may write helper scripts in any language, but nothing
> here requires one. Output: a design document following `templates/design-doc.md`, an estimate file, two ADRs, and
> measurement logs that make your numbers reproducible.

## 1. Scenario

You are the first senior engineer on a new product. Leadership gave you a one-page brief (section 3), a launch in
six months, a team of four, and one rule: **no architecture is accepted until the numbers justify it.** You must
choose one of five products, turn the brief into measurable requirements, estimate load and data volume, calibrate
the estimate against measurements of generated data and a real PostgreSQL instance, design the system, validate the
capacity plan against a stand-in service built from `sdm backend` behind HAProxy, analyze failures, and publish a design
doc that a skeptical reviewer can attack.

The point is not to build the product. The point is to practice the method from the lesson (nine steps) and to learn
how far your estimates are from reality *before* anyone writes code. The stand-in service reproduces the queueing and
failure behaviour of your app tier, not its business logic.

## 2. Prerequisites and environment

```sh
cd /path/to/system-design-mastery
( cd tools && cargo build --release ) && export PATH="$PWD/tools/target/release:$PATH"
export P=$HOME/sdm-work/m00-project; mkdir -p "$P"/{measurements,accept,adr}
cp templates/design-doc.md "$P/design.md"
docker compose -f infra/compose/postgres.yml up -d          # for the storage calibration
docker compose -f infra/compose/haproxy.yml up -d --build   # for the capacity validation (builds sdm:local)
```

Finish labs 4, 5 and 7 first: you will reuse their numbers and commands. Keep every command and seed you use; the
design doc appendix "Experiments and measurements" must reproduce them.

## 3. Choose one product (the brief)

Reference inputs are fixed so that work can be compared and graded; you may change any input if you label the change as
an assumption and justify it in section 2.4 of the design doc. Do not skip the reasons: a changed input that happens to make the
problem easier is the most common way to dodge the project.

| | A. URL shortener | B. News feed | C. Catalog / e-commerce | D. Chat | E. Payments |
|---|---|---|---|---|---|
| `sdm gen trace --kind` | `shortener` | `feed` | `catalog` | `chat` | `payments` |
| Users | 100M new links per month (writes) | 100M DAU, 300M registered | 5M DAU, 2M products | 20M DAU | 5M payments per day |
| Behaviour | read:write = 100:1 | each user follows 200 on average (Zipf, celebrities up to 50M followers); posts 0.5/day; opens feed 10x/day | 20 product-page views/user/day; 3 searches/user/day; 200k orders/day; flash sale spikes 50x for 5 minutes on 100 SKUs | 40 messages sent/user/day; average 3 recipients per message; 25% of DAU connected at evening peak | 3 status/statement reads per payment; salary-day peak is 10x the daily average |
| Record | 500 B per link | feed entry 24 B; post 1 KB | product 5 KB; order with lines 5 KB | message 200 B incl. metadata | ledger: 2 entries of 1,000 B per payment |
| Retention | 5 years | posts forever; feed keeps newest 500 entries per DAU | orders forever | messages 2 years | 7 years |
| Peak factor | 3 | 3 | 4 (browse), 10 (checkout) | 3 | 10 |
| Replication assumed | 3 | 3 | 3 | 3 | 3 (2 synchronous) |
| Hard problem to find | ID generation, redirect availability | celebrity fan-out, tail latency | cache invalidation, stock at checkout | connection fan-out, ordering | idempotency, exactly-once effects, reconciliation |

<details>
<summary>Reference estimates (self-check; open only after you have your own numbers)</summary>

Using 86,400 s/day, 2.592 M s/month, rounded to 3 significant figures:

| | A | B | C | D | E |
|---|---|---|---|---|---|
| Average write rate | 38.6/s | 579 posts/s (116k feed inserts/s with fan-out 200) | 2.3 orders/s | 9,260 msgs/s | 57.9 payments/s |
| Peak write rate | 116/s | 1,740 posts/s (347k feed inserts/s) | 23 orders/s | 27,800 msgs/s | 579 payments/s |
| Average read rate | 3,860/s | 11,600 feed opens/s | 1,160 page views/s, 174 searches/s | 27,800 deliveries/s | 174/s |
| Peak read rate | 11,600/s | 34,700 opens/s | 4,630 views/s, 694 searches/s | 83,300 deliveries/s | 1,740/s |
| Stored data | 3 TB raw (6e9 x 500 B) at 5 years; 9 TB x3 | feed store 1.2 TB (100M x 500 x 24 B), x3 = 3.6 TB | orders 1 GB/day = 365 GB/year; x3 = 1.1 TB | 160 GB/day, 58.4 TB/year, x3 = 175 TB | 10 GB/day = 25.6 TB over 7 years; x3 = 76.7 TB |
| Signature number | 99% of capacity is reads | 50M-follower post = 50M inserts; at 100k inserts/s that is 500 s | flash sale: 100 SKUs absorb a 50x browse spike (about 230k views/s for 5 minutes at the reference peak) while stock decrements must stay exact | 5M connections at 50 KB each = 250 GB RAM | 579 tx/s x 2 durable writes: fsync-bound, not CPU-bound |

Conclusions a good design doc draws: A needs one primary plus cache and replicas, not sharding on day one; B needs a hybrid
fan-out; C is dominated by browse reads and a small contended write path; D is storage- and connection-heavy with modest
write rates per node; E has trivial throughput but the strictest correctness requirements, so the design effort goes into
idempotency and the ledger.
</details>

## 4. Requirements (what your submission must satisfy)

Each requirement is testable by a reviewer or by an acceptance script in section 8.

| ID | Requirement | Test |
|---|---|---|
| R1 | State the chosen product, 8-15 functional requirements (FR1...), prioritized must/should/could, and at least 4 explicit non-goals. | Reviewer checklist; heading 2.2 and 2.4 present |
| R2 | NFR table covering scale, latency (percentile + threshold + measurement point), availability, durability (RPO), consistency, freshness where relevant, security, operability, cost. Every row has a number and a "how measured". | A6 (structure), reviewer |
| R3 | Estimation sheet `estimate.csv` with the 11 required keys (section 8, A1), every assumption labeled A1, A2, ... with a one-line rationale. Average and peak, reads and writes separately. | A1 |
| R4 | Estimation is internally consistent: peak = average x peak factor; storage = records x bytes x retention x replication x overhead; units on every line. | A1 |
| R5 | Sensitivity analysis: pick the 3 assumptions with the largest effect, vary each by 3x up and down, and state which decision flips. | Reviewer; section 3 of the doc |
| R6 | Read/write mix and request sizes are cross-checked against `sdm gen trace --kind <yours>`; disagreements above tolerance are explained or the assumption is changed. | A2 |
| R7 | Bytes per record are calibrated against generated data loaded into PostgreSQL 16 (heap + indexes), within 30% or explained. | A3 |
| R8 | If the design includes a cache, the hit ratio is predicted from a skew model and verified with `sdm sim cache` on a `sdm gen keys` trace, and the cold-cache database load is computed. | A4 |
| R9 | API section with 3-8 endpoints, idempotency and error semantics, pagination style, and which calls are safe to retry. | Reviewer |
| R10 | Data model: access patterns table with QPS and latency targets, an ERD (Mermaid `erDiagram`, cardinalities and keys), and at least three schema decisions with alternatives. | Reviewer; A6 |
| R11 | Architecture diagram where every box cites a number from your estimation (for example "cache: 95% of 11.6k reads/s; DB cannot serve it"), and one read and one write request traced with a per-hop latency budget that sums to under your p99 target. | Reviewer |
| R12 | At least 3 trade-off analyses (options, criteria tied to requirements, decision, revisit trigger) and 2 ADRs in `adr/` with a "Revisit when" line containing a metric and threshold. | A6 (files exist), reviewer |
| R13 | Failure analysis with at least 12 rows covering: each component dying, a slow (not dead) dependency, partition, overload at 1.5x and 10x peak, bad deploy, cold cache or restart, and one data-corruption or duplicate-delivery case; each row has detection, blast radius, user impact, mitigation; at least 3 rows are tested by experiment (section 8, A7). | A7, reviewer |
| R14 | Capacity plan validated: a stand-in of your app tier (`sdm backend` x4 behind HAProxy, configured from your own per-node numbers) meets your latency SLO at scaled peak, survives the loss of one node as you claim, and sheds overload as you claim. Predictions are written before the run. | A5, A7 |
| R15 | SLOs: two SLIs (availability and latency) with targets, error budget in minutes and requests, and a burn-rate alert policy with thresholds. The measured burn rate in a fault-injection run matches your prediction within 25%. | A8 |
| R16 | Evolution: what changes at 3x and 10x peak, the trigger metric and threshold for each, and what you did now to keep the exit open. | Reviewer |

## 5. Load profile (the traces and ramps you will use)

Choose `KIND` for your product. Generate a reproducible trace (seed fixed in this project: 11), then replay a scaled
version of it against the stand-in.

```sh
export KIND=shortener            # shortener | feed | catalog | chat | payments
sdm gen trace --kind $KIND --rate-per-sec 1000 --duration 60s --seed 11 --no-header --out "$P/measurements/trace.csv"
head -3 "$P/measurements/trace.csv"        # columns: ts_offset_ms,method,path,body_len,user_id
cut -d, -f2 "$P/measurements/trace.csv" | sort | uniq -c | sort -rn            # method mix
cut -d, -f3 "$P/measurements/trace.csv" | cut -d/ -f2 | sort | uniq -c | sort -rn | head   # path families
awk -F, '{s+=$4; n++} END {print "avg body bytes:", s/n}' "$P/measurements/trace.csv"
cut -d, -f5 "$P/measurements/trace.csv" | sort | uniq -c | sort -rn | head -5   # heaviest users (skew)
```

Scaled load shapes used by the acceptance tests (rates are against the **stand-in**, not production; section 8 explains
the scale factor `F`):

| Name | Shape | Command fragment | Purpose |
|---|---|---|---|
| steady-peak | constant at scaled peak | `--rps $PEAK_S --duration 120s --warmup 15s` | latency SLO at design load |
| ramp | 20% to 150% of scaled peak | `--rps-profile "0s:$(($PEAK_S/5)),180s:$(($PEAK_S*3/2))" --duration 180s` | find the knee, see overload behaviour |
| spike | peak with a 5x burst | `--rps-profile "0s:$PEAK_S,30s:$PEAK_S,35s:$((PEAK_S*5)),65s:$((PEAK_S*5)),70s:$PEAK_S,120s:$PEAK_S" --duration 120s` | event-driven bursts (flash sale, push) |
| trace replay | the generated trace as is | `--trace "$P/measurements/trace.csv"` | realistic mix; use only if the stand-in path is configured to accept your trace's paths |

The generated data for calibration (counts: quick path 1M rows, full path 20M):

| Product | Data command | Notes |
|---|---|---|
| A | `sdm gen urls --count 1m --seed 11 --dup-rate 0.1 --header --out "$P/measurements/data.csv"` | columns `id,code,long_url,created_at,owner_id` |
| B | `sdm gen graph --users 1m --avg-follows 200 --followee-skew zipf:1.1 --seed 11 --header --out "$P/measurements/data.csv"` | edge count is about `users x avg-follows`: use `--users 100k` for the quick path (20M edges) |
| C | `sdm gen products --count 1m --seed 11 --categories 50 --header --out "$P/measurements/data.csv"` | plus orders from `sdm gen orders` |
| D | `sdm gen messages --count 1m --rooms 100000 --users 500000 --room-skew zipf:1.1 --seed 11 --header --out "$P/measurements/data.csv"` | |
| E | `sdm gen orders --count 1m --users 200000 --seed 11 --header --out "$P/measurements/data.csv"` | use as payments; add your own ledger-entry table sized per your design |

## 6. Service level objectives (defaults; tighten or loosen with justification)

| Product | Availability SLI and SLO | Latency SLI and SLO | Durability / freshness |
|---|---|---|---|
| A | redirects with status below 500, 99.95% per 30 days | redirect under 50 ms server-side, 99% | an acknowledged link is never lost (RPO 0); click counters may lose up to 1 minute |
| B | feed requests with status below 500, 99.9% | feed load under 300 ms, 99% | a post appears in followers' feeds within 10 s, 99% (freshness SLI) |
| C | catalog reads below 500, 99.9%; checkout 99.95% | product page under 200 ms, 99%; checkout under 800 ms, 99% | no oversold stock; search index within 60 s of a catalog change |
| D | message sends accepted, 99.95% | delivery to an online recipient under 500 ms, 99% | an acknowledged message is never lost; order preserved per room |
| E | payment attempts that complete or fail cleanly, 99.99% | authorization under 1 s, 99.5% | RPO 0; no payment applied twice; ledger balances to zero daily |

Compute for your table: the error budget per 30 days in minutes and in requests at your peak and average rates, the
burn-rate thresholds for a 14.4x / 1 h page, 6x / 6 h page and 1x / 3 d ticket, and what each means in minutes of full
outage (14.4x of a 99.9% SLO is 2% of 43.2 min = 0.86 min of budget per hour).

## 7. Milestones

| # | Session | Milestone | Done when |
|---|---|---|---|
| M0 | 1 | Product chosen, brief restated, inputs table and non-goals written | Design doc sections 1, 2.1, 2.2, 2.4 filled; at least 4 non-goals; every vague word in the brief replaced by a number or flagged as an open question |
| M1 | 1 | NFR table complete | Every NFR row has a number and a measurement method; the SLO table from section 6 is copied and adjusted; error budgets computed |
| M2 | 2 | First estimate | `estimate.csv` has all required keys; a one-sentence conclusion ("what is hard") is written; sensitivity table (R5) done; reference estimates opened only after this |
| M3 | 2 | Estimate calibrated against the trace | A2 passes (or differences explained); mix and request sizes updated |
| M4 | 3 | Storage calibrated | Data generated, loaded into PostgreSQL, A3 passes within 30% or explained; index multiplier and bloat factor recorded; estimate revised |
| M5 | 3 | Cache and skew verified (if you have a cache) | A4 numbers recorded; cold-cache load computed; decision "cache yes/no/how big" made with numbers |
| M6 | 4 | API, data model, access patterns | Doc sections 4 and 5 complete; ERD renders; every access pattern has a QPS from your estimate |
| M7 | 4 | Architecture and request-path latency budget | Section 6 complete; diagram where every box cites a number; per-hop budget sums under the p99 target |
| M8 | 5 | Capacity plan validated | Predictions written first; A5 passes at scaled peak; first bottleneck identified and named; section 9 filled with predicted vs measured |
| M9 | 5 | Failure analysis with experiments | At least 12 rows; at least 3 tested with A7 and the results recorded; overload behaviour (1.5x, 10x) written |
| M10 | 6 | SLO and burn-rate validation | A8 passes: measured burn within 25% of predicted; alert table complete |
| M11 | 6 | Trade-offs, ADRs, rollout, evolution | At least 3 trade-offs, 2 ADRs with "Revisit when", rollout table, evolution triggers |
| M12 | 7 | Review and revise | A6 passes; self-review using the order in lesson section 7.3; rubric self-scored; open questions have owners and a way to resolve each |

## 8. Acceptance tests

Run all tests from `$P`. They are POSIX shell plus `awk`, `jq`, `curl`, `psql` (via `docker compose exec`) and `sdm`.
Each prints `PASS` or `FAIL` lines and exits non-zero on any failure. Write each file under `$P/accept/` (copy the
code), and adapt only the parameters at the top.

### Required file: `estimate.csv`

```text
key,value,unit
read_fraction,0.99,ratio
avg_read_qps,3858,req/s
avg_write_qps,38.6,req/s
peak_factor,3,ratio
peak_read_qps,11574,req/s
peak_write_qps,115.7,req/s
bytes_per_record,500,B
records_total,6e9,rows
storage_replicated_bytes,9e12,B
egress_peak_mbps,46,Mbit/s
app_nodes,4,nodes
```

(The example values are the shortener's; replace with yours. Extra keys and rows are allowed. `cache_hit_ratio` and
`cache_bytes` are optional keys used by A4.)

### A1: estimate consistency

```sh
#!/bin/sh
# accept/a1_estimate.sh  : required keys present; peak = avg x factor; storage arithmetic; units sane
f=${1:-estimate.csv}; fail=0
get() { awk -F, -v k="$1" '$1==k {print $2}' "$f"; }
for k in read_fraction avg_read_qps avg_write_qps peak_factor peak_read_qps peak_write_qps \
         bytes_per_record records_total storage_replicated_bytes egress_peak_mbps app_nodes; do
  [ -n "$(get $k)" ] || { echo "FAIL missing key $k"; fail=1; }
done
[ $fail = 0 ] || exit 1
near() { # name actual expected tolerance
  awk -v n="$1" -v a="$2" -v e="$3" -v t="$4" 'BEGIN {
    d = (a > e ? a - e : e - a) / (e == 0 ? 1 : e)
    if (d <= t) { printf "PASS %s rel_err=%.3f\n", n, d; exit 0 }
    printf "FAIL %s actual=%s expected=%s rel_err=%.3f tol=%s\n", n, a, e, d, t; exit 1 }'; }
pf=$(get peak_factor)
near peak_read  "$(get peak_read_qps)"  "$(awk -v a="$(get avg_read_qps)"  -v p="$pf" 'BEGIN{print a*p}')" 0.02 || fail=1
near peak_write "$(get peak_write_qps)" "$(awk -v a="$(get avg_write_qps)" -v p="$pf" 'BEGIN{print a*p}')" 0.02 || fail=1
rf=$(awk -v r="$(get avg_read_qps)" -v w="$(get avg_write_qps)" 'BEGIN{print r/(r+w)}')
near read_fraction "$(get read_fraction)" "$rf" 0.02 || fail=1
# replicated storage must be at least records x bytes x 2 (replication >= 2) and at most x 8 (replication + index + slack)
lo=$(awk -v n="$(get records_total)" -v b="$(get bytes_per_record)" 'BEGIN{print n*b*2}')
hi=$(awk -v n="$(get records_total)" -v b="$(get bytes_per_record)" 'BEGIN{print n*b*8}')
awk -v s="$(get storage_replicated_bytes)" -v lo="$lo" -v hi="$hi" 'BEGIN {
  if (s >= lo && s <= hi) print "PASS storage_replicated within [2x,8x] of raw"
  else { print "FAIL storage_replicated outside [2x,8x] of raw bytes (units? replication? overhead?)"; exit 1 } }' || fail=1
exit $fail
```

### A2: estimate versus generated trace

```sh
#!/bin/sh
# accept/a2_trace.sh : compare read fraction and mean request body to the generated trace
: "${KIND:?set KIND}"; f=estimate.csv; T=measurements/trace.csv
get() { awk -F, -v k="$1" '$1==k {print $2}' "$f"; }
sdm gen trace --kind "$KIND" --rate-per-sec 1000 --duration 60s --seed 11 --no-header --out "$T" || exit 1
rows=$(wc -l < "$T"); [ "$rows" -gt 1000 ] || { echo "FAIL trace too short: $rows rows"; exit 1; }
trace_rf=$(awk -F, '$2=="GET" {r++} END {printf "%.4f", r/NR}' "$T")
est_rf=$(get read_fraction)
awk -v t="$trace_rf" -v e="$est_rf" 'BEGIN {
  d = (t > e ? t - e : e - t)
  printf "trace read fraction %.4f, estimate %.4f, abs diff %.4f\n", t, e, d
  if (d <= 0.05) print "PASS read fraction within 5 points"; else { print "FAIL: update the assumption or explain (design doc 3, sensitivity)"; exit 1 } }'
awk -F, '{s+=$4; n++} END {printf "mean request body bytes: %.1f\n", s/n}' "$T"
```

The trace is a stand-in for production data: if it disagrees with the brief, decide which is right and write down why.
A passing A2 with an unexplained mismatch in the *body* size is still a finding for your doc.

### A3: bytes per record, estimate versus PostgreSQL

Create `schema.sql` for your main table (your data model, section 5 of the doc), then:

```sh
#!/bin/sh
# accept/a3_storage.sh : load generated data into PostgreSQL 16 and compare bytes/row with the estimate
# usage: TABLE=urls DATA=measurements/data.csv sh accept/a3_storage.sh
: "${TABLE:?}" "${DATA:?}"; f=estimate.csv
get() { awk -F, -v k="$1" '$1==k {print $2}' "$f"; }
: "${REPO:?set REPO to the path of the system-design-mastery checkout}"
psqlx() { docker compose -f "$REPO/infra/compose/postgres.yml" exec -T postgres \
          psql -U app -d app -v ON_ERROR_STOP=1 -At "$@"; }
psqlx -c "DROP TABLE IF EXISTS $TABLE CASCADE" || exit 1
psqlx < schema.sql || exit 1                                 # your CREATE TABLE and CREATE INDEX statements
psqlx -c "COPY $TABLE FROM STDIN WITH (FORMAT csv, HEADER true)" < "$DATA" || exit 1
psqlx -c "VACUUM ANALYZE $TABLE"
n=$(psqlx -c "SELECT count(*) FROM $TABLE")
heap=$(psqlx -c "SELECT pg_relation_size('$TABLE')")
tot=$(psqlx -c "SELECT pg_total_relation_size('$TABLE')")
echo "rows=$n heap_bytes=$heap total_bytes=$tot"
awk -v n="$n" -v h="$heap" -v t="$tot" -v est="$(get bytes_per_record)" 'BEGIN {
  per = t / n; d = (per > est ? per - est : est - per) / per
  printf "measured total bytes/row %.1f (heap %.1f), estimate %.1f, rel_err %.2f\n", per, h / n, est, d
  if (d <= 0.30) print "PASS within 30%"; else { print "FAIL: revise bytes_per_record or explain"; exit 1 } }'
```

Export `REPO` (the path of the curriculum checkout) before running. A3's tolerance is on **total** (heap plus indexes) bytes per row because that is what the disk sees.
Record index multiplier and, for update-heavy tables, the measured bloat factor from lab 7.

### A4: cache hit ratio, prediction versus simulation (skip with justification if you have no cache)

```sh
#!/bin/sh
# accept/a4_cache.sh : predicted vs simulated hit ratio. Set S (zipf exponent), K (keyspace), C (capacity in keys).
S=${S:-1.1}; K=${K:-1m}; C=${C:-10000}
sdm gen keys --keyspace "$K" --dist zipf:$S --read-ratio 1.0 --count 2m --seed 11 --no-header --out measurements/keys.csv || exit 1
sdm sim cache --policy lru --capacity "$C" --trace measurements/keys.csv | tee measurements/cache_lru.txt
# Record the simulated hit ratio in estimate.csv as cache_hit_ratio_measured, then:
est=$(awk -F, '$1=="cache_hit_ratio" {print $2}' estimate.csv)
meas=$(awk -F, '$1=="cache_hit_ratio_measured" {print $2}' estimate.csv)
[ -n "$est" ] && [ -n "$meas" ] || { echo "FAIL: add cache_hit_ratio and cache_hit_ratio_measured to estimate.csv"; exit 1; }
awk -v e="$est" -v m="$meas" 'BEGIN { d = (e > m ? e - m : m - e)
  printf "predicted %.3f measured %.3f diff %.3f\n", e, m, d
  if (d <= 0.10) print "PASS within 10 points"; else { print "FAIL: explain the gap (cold start, policy, skew)"; exit 1 } }'
```

Also compute and record, in the doc: database read rate with the warm cache (`peak_read_qps x (1 - hit)`) and with a cold
cache (`peak_read_qps`), and the capacity the database needs.

### A5: capacity plan validated at scaled peak

The stand-in: four `sdm backend` containers behind HAProxy (`infra/compose/haproxy.yml`; backend admin ports 9101-9104,
load balancer on 8080). Configure each backend from **your** per-node model: mean service time `S` ms and `K` concurrent
workers, so one node sustains `K / S` requests/s at full utilization (`mu = K / S`). Pick `F`, the scale factor between
production and the stand-in, so that your scaled peak (`PEAK_S = peak_total_qps / F`) is at most about 50% of the stand-in's
4-node capacity (4 x mu) and at most about 67% with one node lost.

Export the values for the scripts below (`export PEAK_S=800 S_MS=20 K=8 SLO_P99_MS=100`). Worked parameters (use your own): `S = 20 ms`, `K = 8` so `mu = 400 rps/node`; 4 nodes = 1,600 rps; `PEAK_S = 800`
(50% utilization with 4 nodes, 67% with 3).

```sh
#!/bin/sh
# accept/a5_capacity.sh : steady scaled peak must meet the latency SLO with zero client-visible errors
S_MS=${S_MS:-20}; K=${K:-8}; PEAK_S=${PEAK_S:-800}; SLO_P99_MS=${SLO_P99_MS:-100}
for p in 9101 9102 9103 9104; do
  curl -fsS -X POST "http://127.0.0.1:$p/__admin/config" \
    -d "{\"latency_ms\": {\"dist\": \"exp\", \"mean\": $S_MS}, \"error_rate\": 0, \"max_concurrent\": $K, \"queue_len\": 64, \"fail_mode\": \"none\"}" >/dev/null || exit 1
done
sdm util wait-http http://127.0.0.1:8080/ --timeout 30s || exit 1
sdm load http --url http://127.0.0.1:8080/ --rps "$PEAK_S" --duration 120s --warmup 15s --timeout 2s \
  --concurrency 1024 --report json --out measurements/peak.jsonl > measurements/peak.json || exit 1
jq -r '"p50=\(.latency_ms.p50) p99=\(.latency_ms.p99) rps=\(.achieved_rps) status=\(.status_counts) errors=\(.errors) dropped=\(.dropped_client)"' measurements/peak.json
jq -e --argjson slo "$SLO_P99_MS" '
    .latency_ms.p99 <= $slo
    and ((.errors.timeout // 0) + (.errors.connect // 0) + (.errors.reset // 0) + (.errors.other // 0)) == 0
    and (.dropped_client // 0) == 0
    and ((.status_counts["503"] // 0) + (.status_counts["500"] // 0)) == 0' measurements/peak.json >/dev/null \
  && echo "PASS steady peak meets SLO" || { echo "FAIL steady peak"; exit 1; }
# the prediction check: M/M/c waiting at rho = PEAK_S/(4*K/S) must roughly match
sdm sim queue --arrival-rate "$PEAK_S" --service-rate "$(awk -v k=$K -v s=$S_MS 'BEGIN{print 1000*1/s}')" --servers $((4*K)) \
  --service-dist exp --duration 300s --seed 11
```

(The last line models the four nodes as one pool of `4K` workers sharing a queue; the real system is four separate pools
behind a balancer, so measured p99 will be somewhat worse than the simulator's. Write down the gap and the reason.)

Then run the ramp and the overload test and record the knee and the shed behaviour:

```sh
sdm load http --url http://127.0.0.1:8080/ --rps-profile "0s:$((PEAK_S/5)),180s:$((PEAK_S*3/2))" --duration 180s \
  --timeout 2s --concurrency 1024 --interval 5s --report text | tee measurements/ramp.txt
```

At 150% of scaled peak your stand-in is at 75% (4 nodes), so it should not yet shed; for 10x peak use the spike shape
or `--rps $((PEAK_S*4))` (200% utilization) and verify your design's claim: either `503`s appear quickly (bounded queue,
`queue_len` reached) while latency stays bounded, or the claim in your doc says otherwise and is tested that way.

### A6: document structure and artifacts

```sh
#!/bin/sh
# accept/a6_doc.sh : headings, diagrams, ADRs, estimation table
d=${1:-design.md}; fail=0
for h in "## 1. Summary" "## 2. Requirements" "## 3. Estimation" "## 4. API" "## 5. Data model" "## 6. Architecture" \
         "## 7. Trade-offs considered" "## 8. Failure analysis" "## 9. Capacity plan" "## 10. Rollout" "## 11. Open questions"; do
  grep -q "^$h" "$d" || { echo "FAIL missing heading: $h"; fail=1; }
done
fence=$(printf '\140\140\140')
[ "$(grep -c "^${fence}mermaid" "$d")" -ge 2 ]   || { echo "FAIL need >= 2 mermaid diagrams (ERD + architecture)"; fail=1; }
grep -q 'erDiagram' "$d"                    || { echo "FAIL no erDiagram"; fail=1; }
[ "$(grep -c '^| FR[0-9]' "$d")" -ge 8 ]    || { echo "FAIL need >= 8 FR rows"; fail=1; }
[ "$(grep -c '^| NFR[0-9]' "$d")" -ge 6 ]   || { echo "FAIL need >= 6 NFR rows"; fail=1; }
[ "$(ls adr/*.md 2>/dev/null | wc -l)" -ge 2 ] || { echo "FAIL need >= 2 ADRs in adr/"; fail=1; }
grep -qi 'revisit when' adr/*.md             || { echo "FAIL ADRs lack 'Revisit when'"; fail=1; }
grep -q '<!--' "$d" && echo "WARN template guidance comments still present (delete them)"
grep -qE 'TODO|TBD|___' "$d" && { echo "FAIL placeholders remain (TODO/TBD/___)"; fail=1; }
[ $fail = 0 ] && echo "PASS structure"; exit $fail
```

### A7: failure experiments (run at least three; record predictions first)

Each experiment: write the **prediction** (metric, magnitude, duration) in `measurements/predictions.md` *before* running.

```sh
# 1. Lose a node under 70% of peak (tests N+1 and detection delay).
docker compose -f infra/compose/haproxy.yml stop backend4
sdm load http --url http://127.0.0.1:8080/ --rps $((PEAK_S*7/10)) --duration 60s --warmup 0s --timeout 2s \
  --concurrency 1024 --interval 5s --report json --out measurements/lose_node.jsonl > measurements/lose_node.json
jq '{sent, ok_2xx, status_counts, errors, p99: .latency_ms.p99}' measurements/lose_node.json
docker compose -f infra/compose/haproxy.yml start backend4

# 2. One node slow, not dead (tests tail behaviour and balancing policy).
curl -s -X POST http://127.0.0.1:9103/__admin/config -d '{"latency_ms": {"dist": "const", "mean": 400}}'
sdm load http --url http://127.0.0.1:8080/ --rps $((PEAK_S/2)) --duration 60s --warmup 5s --timeout 2s --concurrency 1024 \
  --report json > measurements/slow_node_rr.json
HAPROXY_BALANCE=leastconn docker compose -f infra/compose/haproxy.yml up -d --force-recreate haproxy
sdm util wait-http http://127.0.0.1:8080/ --timeout 30s
sdm load http --url http://127.0.0.1:8080/ --rps $((PEAK_S/2)) --duration 60s --warmup 5s --timeout 2s --concurrency 1024 \
  --report json > measurements/slow_node_lc.json
jq -c '.latency_ms' measurements/slow_node_rr.json measurements/slow_node_lc.json
curl -s -X POST http://127.0.0.1:9103/__admin/config -d '{"latency_ms": {"dist": "exp", "mean": 20}}'

# 3. Overload at 2x total capacity (tests load shedding claim).
sdm load http --url http://127.0.0.1:8080/ --rps $((PEAK_S*4)) --duration 60s --warmup 5s --timeout 2s --concurrency 1024 \
  --report json > measurements/overload.json
jq '{status_counts, errors, dropped_client, p99: .latency_ms.p99}' measurements/overload.json
```

Interpret: experiment 1 should show a short burst of errors or retries during HAProxy's detection window (the health check
runs every 2 s and marks a node down after 3 failures, so the window is up to about 6 s plus in-flight requests;
`option redispatch` and `retries 2` in the shipped config retry connection failures on another server) and then
steady state at higher utilization; compute the expected error count and compare. Experiment 2 should show round-robin
sending a quarter of the traffic to the 400 ms node (so p99 near 400 ms) and least-connections diverting most traffic away
from it; state what the same failure does to your SLO. Experiment 3 must show your claimed shedding behaviour.
Optional experiments: `kill` a backend mid-run with `docker kill sdm-backend2`, `fail_mode: crash_after:N`,
`fail_mode: reset`, and `sdm proxy` in front of one backend with `latency_ms` and `drop_rate`.

### A8: SLO burn-rate prediction versus measurement

Predict the fleet error ratio when one of four backends returns errors at rate `e`, with round-robin and no retries on 500s: `e / 4`.
With `e = 0.2` the prediction is 5%, which at a 99.9% SLO is a burn rate of 50.

```sh
#!/bin/sh
# accept/a8_burn.sh : inject errors on one backend, measure fleet error ratio and burn, compare with prediction
E=${E:-0.2}; SLO=${SLO:-0.999}; PEAK_S=${PEAK_S:-800}
curl -fsS -X POST http://127.0.0.1:9102/__admin/config -d "{\"error_rate\": $E}" >/dev/null
sdm load http --url http://127.0.0.1:8080/ --rps $((PEAK_S/2)) --duration 120s --warmup 10s --timeout 2s \
  --concurrency 1024 --report json > measurements/burn.json
curl -fsS -X POST http://127.0.0.1:9102/__admin/config -d '{"error_rate": 0}' >/dev/null
jq -r --argjson e "$E" --argjson slo "$SLO" '
  (.sent - .ok_2xx) as $bad
  | ($bad / .sent) as $ratio
  | ($e / 4) as $pred
  | "bad=\($bad) sent=\(.sent) ratio=\($ratio) predicted=\($pred) burn=\($ratio / (1 - $slo)) predicted_burn=\($pred / (1 - $slo))"' measurements/burn.json
jq -e --argjson e "$E" '
  ((.completed - .ok_2xx) / .sent) as $r | ($e / 4) as $p
  | (($r - $p) | fabs) <= 0.25 * $p' measurements/burn.json >/dev/null \
  && echo "PASS burn within 25% of prediction" || echo "FAIL: explain (HAProxy retries on 5xx? sampling? health checks?)"
```

(`sent - ok_2xx` counts everything that was not a 2xx, including transport errors; if you want only status errors use `completed - ok_2xx`. If `jq` keys differ in your
build, inspect `jq . measurements/burn.json | head -40` and adapt; the field names come from `tools/CONTRACT.md`.)
Then use the numbers from your SLO table: how long until the 30-day budget is gone at that burn rate, and which alert tiers fire.

## 9. Template walk-through (`templates/design-doc.md`)

Fill the sections in this order, which is not the document order: 2 -> 3 -> 5.1 -> 4 -> 5 -> 6 -> 8 -> 7 -> 9 -> 10 -> 11 -> 1. The
summary is written last. Below, each section lists what a reviewer looks for and a worked fragment from the shortener
(product A), so that you can see the expected density. Do not copy the fragments into a different product.

| Section | What it must contain | Mistakes reviewers flag |
|---|---|---|
| Header table | Author, status, date, reviewers, related ADRs | Status never updated |
| 1. Summary | What, for whom, the key constraint, the headline decision; 3-6 sentences | Describes technology, not the decision; no numbers |
| 2.1 Context and goals | Problem, users, success metric | Goals that cannot be measured |
| 2.2 Functional | FR1..FRn with priority; user-visible verbs | Implementation details as requirements |
| 2.3 Non-functional | Numbers + how measured; SLOs copied exactly | "Fast", "highly available", "scalable" |
| 2.4 Non-goals and constraints | At least 4 non-goals; constraints (team size, cloud, budget, deadline) | Empty, or a restatement of the goals |
| 3 Estimation | Table with formula and result per line; assumptions A1..An; sensitivity; conclusion | Averages only; missing units; false precision |
| 4 API | Endpoints, idempotency, errors, pagination, retry safety | No error semantics; unsafe retries on POST |
| 5 Data model | Access patterns first, then ERD, then decisions with costs | Schema with no queries; ERD without cardinalities |
| 6 Architecture | Diagram, flows, component table | Boxes with no number; no failure behaviour per component |
| 7 Trade-offs | At least 3, with criteria and revisit triggers | Strawman alternatives |
| 8 Failure analysis | At least 12 rows, tested column filled, overload section | Only "component dies" rows; nothing about slow dependencies |
| 9 Capacity plan | Predicted vs measured, headroom, first bottleneck, growth triggers, cost sketch | No measurement; headroom unstated |
| 10 Rollout | Phases with entry/exit/abort metrics and rollback | "Deploy and monitor" |
| 11 Open questions | Each with owner and resolution method | None listed (unbelievable) |
| Appendix A | Every experiment: command with seed, result, conclusion | Numbers without commands |

**Worked fragment, section 3 (shortener).**

| Quantity | Assumption / formula | Result |
|---|---|---|
| New links | A1: 100M per month | 38.6 links/s average (100M / 2.592M s) |
| Reads | A2: 100:1 read:write | 3,860 redirects/s average |
| Peak | A3: peak factor 3 (single-region consumer product) | 116 writes/s, 11,600 reads/s |
| Record size | A4: 500 B (to be calibrated in milestone M4 against PostgreSQL) | 500 B |
| Storage | A5: 60 months x 100M = 6e9 records; 6e9 x 500 B x 3 replicas x 1.5 index and slack | 13.5 TB |
| Egress at peak | 11,600/s x 500 B x 8 | 46 Mbit/s |

Key takeaways: "Writes are tiny (116/s peak) so one primary suffices; reads are 11.6k/s peak and are 95% cacheable, so cache plus
replicas; sharding is a 10x-growth item driven by 13.5 TB, not by QPS."

**Worked fragment, section 8 row.**

| # | Failure | Detection | Blast radius | User impact | Mitigation | Tested? |
|---|---|---|---|---|---|---|
| 3 | Primary DB failover (30-60 s) | replication lag alert, write error rate above 1% for 10 s | all writes | create-link fails; redirects continue from cache and replicas | cache TTL 24 h, replicas serve reads, client retry with idempotency key | A7-1 analogue (node loss) in stand-in; failover itself paper-only |

## 10. Stretch goals

1. **Two designs, one decision.** Produce a second, deliberately different architecture (for example "single PostgreSQL +
   cache" versus "sharded key-value store") with full numbers, and a decision matrix weighted by your NFRs.
2. **Reproduce the knee.** Run the ramp for three values of per-node concurrency `K`, plot p99 versus utilization, and show
   the knee moves as `sdm sim queue` predicts.
3. **Cost model.** Add a monthly cost table using public price structure (compute, storage, egress, cross-AZ); find the dominant term and the
   design change that halves it. State all prices as assumptions with a date.
4. **Peak-factor study.** Use `sdm gen events --burst "at=10m,len=30s,x=20"` to create a spike dataset, measure the burst-to-average
   ratio, and use it to justify (or overturn) your peak factor.
5. **Multi-region sketch.** Add a second region: what does RTT do to your write path and consistency promises? Quantify with `sdm proxy --listen :P --upstream HOST:PORT` plus `latency_ms` set to your assumed inter-region delay (for example 35 for a 70 ms round trip, after checking in lab 3 whether the proxy applies the delay once or twice per request).
6. **Game day.** Have a peer choose a fault from the A7 menu without telling you; detect it from metrics alone (start `infra/compose/observability.yml` and scrape what you can) and write the 1-page incident note using `templates/postmortem.md`.
7. **Runbook.** Write a runbook (`templates/runbook.md`) for the top two alerts in your burn-rate policy.
8. **Review swap.** Review a peer's doc using `templates/review-checklist.md` and the order in lesson section 7.3; log at least five quantified comments rated blocking / strong / nit.

## 11. Deliverables

Create this directory (it is yours; do not commit it to the curriculum repo unless you keep a personal fork):

```text
my-solution/
  design.md                  design doc using the headings of templates/design-doc.md (all 11 sections + appendix)
  estimate.csv               machine-readable estimate (A1 keys)
  schema.sql                 DDL used in A3
  adr/0001-<decision>.md     ADR 1 (use templates/adr.md); includes "Revisit when"
  adr/0002-<decision>.md     ADR 2
  measurements/              trace.csv (or the command to regenerate it), *.json reports, predictions.md, cache_lru.txt
  accept/                    a1..a8 scripts as you ran them, plus a RESULTS.md with date, seed, and PASS/FAIL lines
  self-review.md             rubric self-score with one sentence of evidence per criterion, and your 5 biggest doubts
```

Every number in `design.md` has a unit and either a derivation, or a pointer to a file in `measurements/`. Every
experiment lists its command and `--seed`. The doc is 4-10 pages: cut anything that does not support a decision.

## 12. Grading rubric (100 points)

Score each criterion at a level; use the points listed. "Evidence" is something a reviewer can open and check.

| Criterion (weight) | Exemplary (full) | Proficient (about 75%) | Developing (about 50%) | Insufficient (about 20% or 0) |
|---|---|---|---|---|
| Requirements and NFRs (10) | Every NFR has number, percentile or window, measurement point; non-goals are real; SLOs copied exactly into section 2.3; error budgets computed | Mostly measurable; one or two vague rows; budgets present | Several adjectives instead of numbers; no measurement method | Requirements restate the brief; no NFRs |
| Estimation (15) | All A1 keys; assumptions labeled and justified; peak and average, read and write; units and arithmetic correct throughout; sensitivity analysis flips a decision; one-sentence conclusion drives the design | Correct arithmetic; sensitivity present but no decision flipped; minor unit slips | Averages only or arithmetic errors above 2x; assumptions unlabeled | Missing or wrong by 10x without notice |
| Calibration against measurement (15) | A2, A3, A4 pass or every gap is explained and the estimate revised; commands, seeds and raw numbers in the appendix | Two of three calibrations done and revised | One calibration, estimate not revised | None |
| API and data model (10) | Access patterns with QPS first; ERD with cardinalities and keys; idempotency and retry semantics; at least three schema decisions with costs | Complete but one weak area (no QPS on patterns, or no retry semantics) | Schema without access patterns, or an API without errors | Missing |
| Architecture (10) | Each box cites a number; both request paths traced with a latency budget that sums under target; scaling axis per component; deep dive on the hardest part | Boxes mostly justified; latency budget present but rough | Diagram only; boxes unjustified | Technology list |
| Trade-offs and ADRs (8) | At least 3 trade-offs with real alternatives, criteria tied to requirements, revisit triggers with metrics; two ADRs | Three trade-offs, weak alternatives or triggers | One or two; no triggers | None |
| Failure analysis (12) | At least 12 rows including slow-not-dead, overload at 1.5x and 10x, cold cache, duplicates; at least 3 tested with predictions written first and compared; mitigations specific (timeouts, budgets, shedding) | 10-12 rows; two tested; predictions after the fact | Component-dies rows only; nothing tested | Happy path only |
| Capacity plan and SLO validation (12) | A5 and A8 pass; predicted-vs-measured table; first bottleneck named; headroom stated with N+1 or zone-loss reasoning; burn-rate policy with thresholds; growth triggers | A5 passes; A8 partly; headroom stated | Capacity numbers without a load test | No capacity plan |
| Communication and process (8) | A6 passes; summary stands alone; diagrams render; self-review is honest and specific; open questions have owners | Minor structural gaps | Template left with guidance comments and placeholders | Not a design doc |

Scoring bands: 90-100 distinguished (publishable as a team design doc); 75-89 solid; 60-74 passes (the method is
understood, execution is thin; repeat the weakest milestone); below 60 repeat the project with a different product.
A design with a single wrong-by-10x number that the sensitivity analysis would have caught is capped at 80 total.
