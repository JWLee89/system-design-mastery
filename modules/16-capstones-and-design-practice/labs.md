# Module 16 labs: capstone scenario scripts and failure-gauntlet schedules

Ten labs that build the machinery the four capstones need: a calculator, a scenario runner, load-versus-latency curves with the knee marked, the
marketplace flash-sale script, the chat scaling and storm scripts, the exactly-once reconciliation harness, and the ten-scenario gauntlet split into three
schedules. Each lab produces a script or a measured table that you reuse in `project.md`. They use `sdm` and Docker commands only; the application under test
is whichever system you built in modules 14, 15a and 15b (the marketplace is the default target).

Every lab has a falsifiable expectation (write the prediction in `design/predictions.md` and commit it before running) and a **Break it** step. Numbers
marked hardware-dependent move with your machine; record exact values (date, git SHA, commands, seeds, raw numbers). Level terms L0-L3 are defined in
`project.md` section 1.

Language policy: shell, SQL, HTTP, Docker, `sdm`. The Rust calculator in the README is optional; Lab 1 asks for the same calculator in any language.

---

## 0. Common setup (do once)

```sh
# From the repo root.
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
sdm gen users --count 3 --seed 42 && sdm load http --help | head -3
mkdir -p capstone/{spec,design/adr,deploy,scenarios,results,tests} && cd capstone
export COMPOSE_PROJECT_NAME=cap
# Stacks you will use (infra/README.md): postgres-replica.yml (primary + 2 replicas + pgbouncer), redis.yml, kafka.yml,
# haproxy.yml (HAProxy + 4 sdm backends), clickhouse.yml, elasticsearch.yml, observability.yml (Prometheus, Grafana, Jaeger).
docker compose -f ../infra/compose/observability.yml up -d --wait       # keep running for all labs
```

Conventions used in every scenario script:

* Each script starts with `set -eu`, exports a `SEED`, writes raw `sdm load ... --out results/NAME.json` files, and ends with a verification step that exits 1 on a violated invariant.
* A load run is open-loop. Set `--concurrency` to at least `rps x p99_seconds x 4`; check `dropped_client` is 0 in the report, otherwise the generator, not your system, was the bottleneck.
* "Predicted" values go in a table `design/predictions.md` with columns `scenario, metric, predicted, measured, verdict` before the run.

---

## Lab 1: The capacity calculator and a measured node ceiling

### Goal

Reproduce the marketplace's 5,000 rps peak, size the app tier for N-1 failure-domain survival, then replace the assumed `cpu_ms_per_req` with a measured value.

### Setup

```sh
# Calculator: write it in any language; inputs are assumptions, outputs peak rps and nodes. Reference numbers below.
sdm backend --port 8201 --name probe &
curl -s -XPOST localhost:8201/__admin/config -d '{"cpu_ms":4}'        # 4 ms of busy-spin per request
```

### Tasks

1. Peak rps `= users x dau_fraction x reqs_per_dau_day / 86,400 x peak_factor` for 20M users, 15% DAU, 40 requests, factor 3.6.
2. Nodes with 8 cores at 60% target utilization and 4 ms of CPU per request: `per_node = cores x util x 1000 / cpu_ms`; `base = ceil(rps/per_node)`; for `d` failure domains `ceil(base x d/(d-1))`.
3. Measure the real ceiling: step the offered rate and find where p99 exceeds 10x the unloaded p99:
   `for r in 200 400 800 1200 1600 2000; do sdm load http --url http://localhost:8201/ --rps $r --duration 20s --warmup 5s --concurrency 1024 --report json --out results/ceil_$r.json; done`
   then extract `latency_ms.p99` and `achieved_rps` with `jq` or any JSON tool.
4. Compare the knee with `sdm sim queue --arrival-rate L --service-rate MU --servers C --service-dist const --duration 120s` using `C` = your core count and `MU = 1000/cpu_ms`.
5. Re-run the calculator with your measured per-request CPU; state the new node count.

### What to measure

Predicted versus measured `per_node` rps; the knee (the rate where p99 doubles); node counts for 1, 2, 3 and 4 domains.

### Expected observations

* Peak: `20M x 0.15 x 40 / 86,400 x 3.6 = 5,000 rps`. `per_node = 8 x 0.6 x 1000 / 4 = 1,200 rps`; `base = ceil(5000/1200) = 5`; 2 domains: 10; 3 domains: 8; 4 domains: 7.
  Overhead of surviving one domain loss is `1/(d-1)`: 100%, 50%, 33%.
* Your machine may have fewer than 8 cores; the `sdm backend` busy-spin saturates at `cores x (1000/cpu_ms)` requests/s (a 4-core laptop: 1,000 rps), and p99 explodes close to that value (the hockey stick; hardware-dependent).
* The simulator's knee matches the measured one within about 15% when the service-time distribution is constant.

### Break it

Add `latency_ms` jitter (lognormal) in addition to `cpu_ms` and re-measure the knee: the tail widens before the mean does, so the p99 knee moves left. Report both knees.

### Reflection

1. Why are three zones cheaper than two for the same survivability? 2. Which resource binds first in the marketplace, and why is it not the app tier?

### Cleanup

`kill %1`

---

## Lab 2: A scenario runner and the timeline joiner

### Goal

Build the tool that all gauntlet scripts use: a schedule file executed in real time that emits one JSON line per step, and a joiner that computes time-to-detect (TTD), time-to-mitigate (TTM) and time-to-recover (TTR) from your own metrics.

### Setup

```sh
cat > scenarios/run.sh <<'EOF'
#!/bin/sh
# usage: scenarios/run.sh schedule.tsv [--run]   (schedule: at_seconds <TAB> label <TAB> shell command)
SCHED=$1; RUN=$2; T0=$(date +%s)
while IFS="$(printf '\t')" read -r at label cmd; do
  case "$at" in ''|\#*) continue;; esac
  if [ "$RUN" = "--run" ]; then now=$(( $(date +%s) - T0 )); [ "$at" -gt "$now" ] && sleep $(( at - now )); fi
  ts=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  printf '{"t":%s,"wall":"%s","label":"%s","cmd":"%s"}\n' "$at" "$ts" "$label" "$(printf %s "$cmd" | sed 's/"/\\"/g')" | tee -a results/timeline.jsonl
  [ "$RUN" = "--run" ] && sh -c "$cmd" || true
done < "$SCHED"
EOF
chmod +x scenarios/run.sh
printf '0\tbaseline\techo start\n120\tS1 kill backend2\tdocker kill cap-backend2-1\n180\tS1 heal\tdocker start cap-backend2-1\n' > scenarios/demo.tsv
scenarios/run.sh scenarios/demo.tsv          # dry run prints only
```

### Tasks

1. Start the HAProxy stack: `docker compose -f ../infra/compose/haproxy.yml up -d --wait` (port 8080, stats on 8404). Use its container names (check with `docker ps`) in the schedule.
2. Run baseline load `sdm load http --url http://localhost:8080/ --rps 800 --duration 4m --warmup 20s --interval 1s --report json --out results/s1.json` in the background and the schedule with `--run` in the foreground.
3. Write a tiny script that reads `results/s1.json` interval series and `results/timeline.jsonl` and prints: first interval after the kill with an error rate above 1% (impact start); first interval after which error rate stays below 0.1% for 10 s (TTM); the interval at which p99 returns to within 20% of baseline (TTR).
4. Define TTD as the time at which an alert rule you wrote (Prometheus rule on error ratio over 15 s, or a poll of `GET :8404/;csv`) fires; compute it as alert-fire time minus fault start.
5. Create a row in `design/predictions.md` for this scenario before running (predict error rate during the detection window, TTD, TTM).

### What to measure

TTD, TTM, TTR, error-budget burn (bad requests during the incident divided by the monthly budget of the SLO).

### Expected observations

* HAProxy health checks (default every 2 s, fall 3) eject a dead backend in about 5-10 s; during that window roughly `1/4` of requests fail or are retried (error rate near 25% if the client does not retry), then 0.
* TTR is a few seconds after the heal (the backend returns after `rise` successful checks).
* Wall-clock drift of the runner is under 1 s per step.

### Break it

Use a slow health check (interval 10 s, fall 5) and show how TTM grows to about 50 s; plot error-budget burn in both configurations.

### Reflection

1. Which of TTD, TTM, TTR does a retry budget improve? 2. Why must the hypothesis be committed before the run?

### Cleanup

`docker compose -f ../infra/compose/haproxy.yml down -v`

---

## Lab 3: Load versus latency curves and the knee

### Goal

Produce the single most useful artifact in `RESULTS.md`: p99 against offered load for a real service, with the saturation point marked, and compare to queueing theory.

### Setup

The marketplace read path, or any of your earlier services, listening at `LB`. Seeds: trace 42.

```sh
sdm gen trace --kind catalog --rate-per-sec 5000 --duration 10m --seed 42 --out results/catalog.trace
```

### Tasks

1. Run seven steps at 10%, 25%, 50%, 70%, 85%, 100% and 120% of your predicted saturation: `sdm load http --url $LB --trace results/catalog.trace --rps R --duration 90s --warmup 30s --concurrency 2048 --report json --out results/step_R.json`.
2. Tabulate `achieved_rps`, p50, p99, p999, error rate, `dropped_client`. Mark the knee (p99 doubles versus the 50% step) and the cliff (achieved falls below offered by over 2%).
3. Fit `p99(rho)` to `base / (1 - rho)` using the 50% and 85% points; predict p99 at 95% and compare with measurement.
4. Add a second app node behind `haproxy.yml` or `nginx.yml` and repeat; report the scaling efficiency `knee_2 / (2 x knee_1)`.
5. Open versus closed loop: rerun the 100% step with `--concurrency 16` (which makes the generator effectively closed-loop and counts `dropped_client`), and show how p99 looks artificially good.

### What to measure

Knee and cliff rps; p99 at each step; scaling efficiency; apparent p99 under a closed-loop generator.

### Expected observations

* p99 is flat to 50-70% of saturation, rises sharply by 85%, and explodes by 100%; above it p99 is bounded only by timeouts and errors rise.
* The model `base/(1-rho)` is accurate for the 70-90% range and under-predicts near 100% (hardware-dependent).
* Two nodes scale at 1.6-1.95x unless a shared bottleneck (single DB primary) binds first, in which case efficiency drops visibly; name it.
* The low-concurrency run reports a much better p99 while `dropped_client` is large: coordinated omission demonstrated.

### Break it

Throttle the database container (`docker update --cpus 0.5 cap-postgres-1`) and show the knee moves left and the bottleneck switches from the app to the database.

### Reflection

1. Where would you put your SLO relative to the knee? 2. What metric would tell you that you are at 70% in production?

### Cleanup

`docker update --cpus 0 cap-postgres-1` (restore) and clear `results/step_*.json` if needed.

---

## Lab 4: Marketplace flash sale script (`scenarios/run-flash.sh`)

### Goal

Script the flash sale of capstone 1 so that one command runs baseline load plus a 30 s spike on one SKU with 500 units, and the script verifies the invariants.

### Setup

```sh
docker compose -f ../infra/compose/postgres.yml up -d --wait && docker compose -f ../infra/compose/redis.yml up -d --wait
sdm backend --port 9100 --name psp &
curl -s -XPOST localhost:9100/__admin/config -d '{"latency_ms":{"dist":"lognormal","mean":80,"p99_factor":6},"error_rate":0.005}'
seq 1 60000 | sed 's#^#/v1/checkout?sku=777\&user=#' > scenarios/flash_paths.txt
```

Seeds: baseline trace 42; flash users shuffled with seed 1601 (`shuf --random-source=<(yes 1601)`; GNU `shuf`).

### Tasks

1. Write `scenarios/run-flash.sh` that: resets stock to 500 for SKU 777; starts baseline load `--trace results/catalog.trace --rps 1500 --duration 4m`; at +60 s starts `sdm load http --url $LB --method POST --path-file scenarios/flash_paths.txt --rps-profile "0s:100,2s:2000,32s:2000,34s:100" --duration 40s --concurrency 2000 --report json --out results/flash.json`; waits; runs the invariant queries.
2. Invariants (exit 1 on failure): `orders for sku 777 <= 500`; `stock >= 0`; `sold = 500` when demand exceeded stock; no user has more than one order for the SKU (limit 1); no order lacks a payment record and none is `pending` over 60 s.
3. Implement and compare, in order: (a) pessimistic lock, (b) atomic conditional update, (c) Redis gate in front of (b) with TTL reservations. For each record success count, p99 of baseline traffic during the spike (collateral damage), `dropped_client`, and lock waits sampled from `pg_stat_activity`.
4. Cold flag: after sold-out, the service answers "sold out" from memory in under 50 ms; verify with the spike's second half.

### What to measure

Oversold count (0); collateral p99 on baseline requests during the spike for each variant; time to sell out; sold-out response p99.

### Expected observations

* (a) collapses the baseline: connections held while waiting for the lock; p99 of unrelated browse requests rises sharply as the pool exhausts. (b) holds with a short critical section: sells out in about `500 / (conditional-update rate)` seconds, well under the spike. (c) keeps the DB load smallest.
* All variants: oversold exactly 0 because the DB predicate is the arbiter.
* 60,000 attempts for 500 units: 119 attempts per unit; about 99.2% of requests must be rejected cheaply.

### Break it

`docker restart cap-redis-1` right after the sell-out begins (gate state lost) and verify the DB still prevents oversell and the gate rebuilds from DB truth. Then `kill -9` the app during a payment call and verify the reconciler resolves the pending order within its interval.

### Reflection

1. Which layer is the safety mechanism and which is load control? 2. What happens to reservations whose payment fails?

### Cleanup

`kill %1; docker compose -f ../infra/compose/postgres.yml down -v; docker compose -f ../infra/compose/redis.yml down -v`

---

## Lab 5: Chat connection scaling and the extrapolation table

### Goal

Measure per-connection memory and CPU at four or more scales, fit the models, name the first binding limit, and extrapolate to 1M connections with an uncertainty factor.

### Setup

Your gateway listens on ports 9001-9004 (several ports sidestep the 65,535 ephemeral-port limit per source IP and destination tuple).

```sh
ulimit -n 1048576 2>/dev/null || ulimit -n 65535          # check the effective value with: ulimit -n
printf 'ping\n' > ping.txt
```

### Tasks

1. For N in 1,000, 2,000, 5,000, 10,000, 20,000 (more if you can): hold N connections for 60 s (`sdm load tcp --addr localhost:9001 --payload-file ping.txt --rps N --duration 60s --concurrency N`, or your own connection holder) and record gateway RSS, CPU%, open descriptors (`ls /proc/PID/fd | wc -l` or `lsof -p PID | wc -l`), and p99 echo latency.
2. Fit each resource to `a + b x N` (memory) or `a + b x rate` (CPU); report `b` (bytes per connection, CPU-ms per message) and the residuals.
3. Message path: `sdm gen messages --rooms 10000 --users 200000 --room-skew zipf:1.2 --count 5m --seed 42 --out msgs.csv`; replay into the sender API; build a delivery latency histogram (send timestamp to receiver socket write on the same host) and pipe it to `sdm util histogram`.
4. Fan-out curve: CPU per delivery for rooms of size 2, 20, 200, 2,000.
5. Extrapolate: gateways for 1M connections `= ceil(1M x bytes_per_conn / (RAM_per_node x 0.6))` and the CPU-bound count; add an uncertainty factor of 1.5-3x; state which limit binds first (descriptors, memory, CPU, per-node bandwidth).
6. Write the table of what the extrapolation cannot show.

### What to measure

Bytes per connection; CPU per message; descriptors; p50/p99/p999 delivery; fan-out cost per delivery by room size.

### Expected observations

* Memory is linear in connections with a per-connection cost of 10-50 KB depending on buffers (hardware- and implementation-dependent): 1M x 30 KB = 30 GB, so 10 gateways at 100k connections each with N+2 spare.
* The fan-out cost per message rises roughly linearly with room size; very large rooms need batching or pull-on-read.
* Without `ulimit -n` raised, connection N+1 fails at 1,024 or 65,535: the first binding limit is configuration, not hardware.

### Break it

Reduce the descriptor limit to 4,096 and show the gateway rejects connections and logs `EMFILE`; verify the process does not crash and that health checks fail so the LB removes it.

### Reflection

1. Which resource scales with message rate rather than connection count? 2. Why does Docker Desktop on macOS change what you measure?

### Cleanup

Stop the gateway; `rm -f msgs.csv ping.txt`.

---

## Lab 6: Presence and reconnect storms

### Goal

Measure how long presence takes to correct after silent client deaths, and compare uncontrolled versus jittered reconnects after a gateway failure.

### Setup

Presence is a Redis key with a 90 s TTL refreshed by a 30 s heartbeat; your gateway also sweeps every 10 s. Start `redis.yml`. 20,000 simulated clients (your simulator, or one connection per client via `sdm load tcp`).

### Tasks

1. Start 20,000 clients heartbeating every 30 s. Kill 30% of the client processes with `kill -9` (no FIN). Poll `presence:*` counts once per second; record the time until the count falls to 70%.
2. Compute the bound: TTL (90 s) plus sweep (10 s) at most; verify the distribution of flip times lies between `TTL - heartbeat` and `TTL + sweep`.
3. Reconnect storm: kill a gateway holding 10,000 connections. Variation A: clients retry after a fixed 1 s. Variation B: exponential backoff (base 1 s, cap 30 s) with full jitter. Record the auth endpoint request rate per second (`sdm load http` is not needed; count from the auth stub's access log) and time to 95% reconnected.
4. Add `sdm proxy --listen :9101 --upstream localhost:9001 --admin :9191` in front of the gateway and use `POST /faults {"refuse":true}` for 10 s to simulate the gateway being down; then clear with `DELETE /faults`.

### What to measure

Time-to-stale-correct; reconnect rate peak and duration for A and B; auth saturation.

### Expected observations

* Presence flips 60-100 s after silent death (between TTL minus one heartbeat and TTL plus sweep), clean closes within a second.
* A: peak near `10,000 / 1 s = 10,000` connection attempts in the first second, repeating in waves until done, and the auth stub saturates; B: peak about `10,000/30 = 333`/s, completion in 30-60 s without auth saturation.

### Break it

Use `{"blackhole": true}` instead of `refuse`: clients wait on timeouts, so the detection time depends on their connect timeout; show connection pile-up on the client side.

### Reflection

1. Why does the reconnect storm hit the session store and auth first? 2. How do you protect the system when a whole region's clients reconnect?

### Cleanup

Kill the simulators and proxy.

---

## Lab 7: Exactly-once effect: crash, replay, duplicate producers

### Goal

Build the reconciliation harness for capstone 3 and use it to verify that crashes, replays and duplicate producers do not change the OLAP table.

### Setup

```sh
docker compose -f ../infra/compose/kafka.yml up -d --wait && docker compose -f ../infra/compose/clickhouse.yml up -d --wait
sdm gen events --count 10m --seed 42 --rate-per-sec 20000 --burst "at=2m,len=60s,x=10" --out results/events.csv     # quick path: 2m
```

`event_id` assignment (your choice, document it): for example `producer_id:seq` or `partition:offset`. The processor writes batches identified by `(topic, partition, first_offset, last_offset)` and records each batch in a ledger table after the data lands; on restart it recomputes the same batch boundaries.

### Tasks

1. **Reconciliation job.** Per hour and country: `count(*)` and an order-independent checksum from the OLAP table versus the source (`sdm util checksum results/events.csv` for the whole file; per-slice checksums by splitting the file with `awk`). Output a report and exit 1 on any difference.
2. **Crash test (AT-A1).** `kill -9` the processor five times at random times (a script that sleeps a random 20-90 s each time, seed 1602) during a 10-minute run. Run the reconciliation.
3. **Sink outage (AT-A2).** Stop ClickHouse for 3 minutes. Predict drain time `lag / (capacity - arrival_rate)` before restart; compare.
4. **Replay (AT-A3).** Reset consumer offsets (`rpk group seek` in the Redpanda container, or a new group id) and reprocess the first 2M events into the same table; the table must not change.
5. **Duplicate producers (AT-A6).** Run the producer twice concurrently with the same file; counts must equal the distinct set.
6. **Poison and schema (AT-A5).** Mix 0.1% malformed lines into the input (`awk 'BEGIN{srand(1603)} {if (rand()<0.001) print "garbage"; else print}'`) and verify they land in the DLQ topic with coordinates, and the stream never stalls for more than 10 s. Add a column to later events and verify old and new versions are accepted.

### What to measure

Reconciliation difference in rows (must be 0); max lag; drain time versus prediction; DLQ count versus injected count; freshness p99.

### Expected observations

* With deterministic batches and the ledger, the difference is 0 after every crash; a naive at-least-once insert shows duplicates equal to the replayed batch size per crash (up to one batch each).
* Drain time within about 20% of the prediction if capacity is measured under the same conditions.
* A `ReplacingMergeTree` without `FINAL` can transiently double count; `FINAL` or `argMax` queries are exact but slower.
* Count equality catches duplicates and losses; XOR-based checksums can cancel when an item appears twice, so use both.

### Break it

Remove the ledger/dedup token and rerun the crash test to show the duplicates and how the reconciler reports them (the failing run is the evidence for the ADR).

### Reflection

1. Where is the window between data landing and ledger write, and how does the retry reach the same state? 2. What changes if the sink supports transactions?

### Cleanup

`docker compose -f ../infra/compose/kafka.yml down -v; docker compose -f ../infra/compose/clickhouse.yml down -v`

---

## Lab 8: Gauntlet schedule A: node loss, replica lag, partition, thundering herd (scenarios 1, 4, 2, 5)

### Goal

Run four of the ten scenarios from one schedule with hypotheses, alerts and verification.

### Setup

```sh
docker compose -f ../infra/compose/postgres-replica.yml up -d --wait
docker compose -f ../infra/compose/redis.yml up -d --wait
docker compose -f ../infra/compose/haproxy.yml up -d --wait
sdm proxy --listen :6543 --upstream localhost:5432 --admin :8191 &       # app -> primary DB goes through this
sdm proxy --listen :6390 --upstream localhost:6379 --admin :8192 &       # app -> cache goes through this
```

Baseline: the marketplace at 1,500 rps from `results/catalog.trace` for the whole schedule; write the hypotheses and predicted TTD, TTM, error rate and data-loss window per scenario in `design/predictions.md` first.

### Tasks (the schedule, `scenarios/gauntletA.tsv`)

| At (s) | Step | Command |
|---|---|---|
| 0 | baseline | start load: `sdm load http --url $LB --trace results/catalog.trace --rps 1500 --duration 30m --interval 1s --out results/gA.json &` |
| 300 | S1 app node loss | `docker kill cap-backend2-1`; heal at 420 with `docker start` |
| 600 | S1b replica loss | `docker stop cap-replica1-1` (check name), heal at 720 |
| 900 | S4 replica lag | `docker compose -f ../infra/compose/postgres-replica.yml exec -T replica1 psql -U app -d app -c "SELECT pg_wal_replay_pause()"` under write load; resume at 1,020 with `pg_wal_replay_resume()` |
| 1,200 | S2 partition (app to DB) | `curl -XPOST localhost:8191/faults -d '{"partition":true}'`; heal at 1,260 with `curl -XDELETE localhost:8191/faults` |
| 1,320 | S2b partition (app to cache) | same on `:8192` |
| 1,500 | S5 thundering herd | `docker compose -f ../infra/compose/redis.yml exec -T redis redis-cli FLUSHALL` with a concurrent `sdm load http --rps-profile "0s:1500,5s:4500,20s:1500" --duration 30s` |

Run `scenarios/run.sh scenarios/gauntletA.tsv --run`. After each scenario wait 5 minutes (the schedule's gaps) and run the verification: checksum of acknowledged orders versus durable rows, replica lag zero, pools drained, error rate below SLO.

### What to measure

Per scenario: TTD, TTM, TTR, error-budget burn, stale-read rate (S4: fraction of reads right after a write that do not see it), DB QPS peak (S5), whether connections or pools exhausted (S2).

### Expected observations

* S1: error burst bounded by health-check detection; capacity after loss `< 80%` utilized if N+1 sized.
* S4: stale-read rate rises to the fraction of reads going to replicas if no read-your-writes routing exists; with routing it is about 0 for the writing user. Lag alert fires within one evaluation interval.
* S2: with timeouts below the caller deadline, requests fail fast (error rate up, latency bounded) and recover without restarts; without timeouts, pools exhaust and recovery requires restart.
* S5: DB QPS spikes toward `request rate x 100%` without coalescing; with single-flight, jittered TTLs and stale-while-revalidate it stays under saturation and p99 recovers within 60 s.
* Expect to miss at least one hypothesis: that is the point.

### Break it

Remove one safeguard (the timeout in S2, single-flight in S5) and rerun that scenario only; keep both runs in `results/`.

### Reflection

1. Which scenario had the longest TTD and what alert would have shortened it? 2. Which hypothesis was wrong and why?

### Cleanup

Kill proxies; `docker compose ... down -v` for the three stacks.

---

## Lab 9: Gauntlet schedule B: slow disk, DNS, certificate expiry (scenarios 3, 7, 8)

### Goal

Run the three scenarios that `sdm` alone cannot inject, using the substitutes the README names, and document what you used.

### Setup

```sh
docker compose -f ../infra/compose/postgres.yml up -d --wait
docker compose -f ../infra/compose/nginx.yml up -d --wait
```

### Tasks

1. **S3 slow disk.** Throttle writes on the DB container's volume if your Docker supports it (for example run the DB with `--device-write-bps /dev/vda:2mb`; Docker Desktop support varies, so check `docker info`). Otherwise create fsync pressure on the same volume with `docker compose -f ../infra/compose/postgres.yml exec -T postgres pgbench -U app -c 32 -j 4 -T 120 -N app` after `pgbench -i -s 50 app`. Record commit latency (`pg_stat_database`, `track_io_timing`), queue depth in the app, and which traffic degrades first.
2. **S7 DNS.** In a compose network where the app resolves `db` by name, stop the resolver (or remove the network alias) while the app runs; measure existing-connection behavior versus new-connection behavior. Then change the alias to a new IP (a "failover") and see how long the app keeps using the stale address given its resolver cache TTL. Check that the process never crashes on a resolution error.
3. **S8 certificate expiry.** Create a CA and a leaf valid for 10 minutes:

   ```sh
   openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.crt -subj /CN=lab-ca -days 1
   openssl req -newkey rsa:2048 -nodes -keyout leaf.key -out leaf.csr -subj /CN=localhost
   openssl x509 -req -in leaf.csr -CA ca.crt -CAkey ca.key -CAcreateserial -out leaf.crt -days 1   # for a 10 minute leaf use `openssl ca` with -startdate/-enddate (YYMMDDHHMMSSZ) or the faketime approach below
   ```

   If you cannot issue a 10 minute leaf, run the TLS terminator in a container under `faketime` (or set the container clock offset) so the certificate appears to expire during the run. Terminate TLS at nginx, drive `sdm load http --url https://localhost:8443/ ...` (add `--header` as needed; use `curl --cacert ca.crt` for probes), and watch handshakes fail after expiry while established keepalive connections continue.
4. Write the alert that would have fired (days-to-expiry below 14 as a Prometheus expression on a probe) and record whether you or an alert noticed first.

### What to measure

Commit p99 and degradation order (S3); new versus existing connection failures and recovery without restart (S7); handshake failure fraction and the time until established connections die (S8).

### Expected observations

* S3: commit latency spikes first, then queue depth and app p99; with bounded pools and load shedding, checkout degrades before browse; without bounds memory grows.
* S7: existing connections are unaffected; new connections fail; a resolver that caches for the record's TTL keeps using the old IP after failover for up to the TTL (state your value).
* S8: 100% of new handshakes fail after expiry; keepalive connections continue until closed, then fail; the alert at 14 days would have fired long before.

### Break it

Disable the app's connection retry on DNS failure and show the crash loop; then add last-known-good caching and rerun.

### Reflection

1. Which of these three would your monitoring have caught first? 2. Which is the least reversible mistake?

### Cleanup

`docker compose ... down -v`; `rm -f ca.* leaf.*`

---

## Lab 10: Gauntlet schedule C: poison message, bad deploy, region loss (scenarios 6, 10, 9) and the rerun

### Goal

Run the three scenarios that leave scar tissue last, then perform the required second run of the failed scenarios and write the gauntlet report.

### Setup

```sh
docker compose -f ../infra/compose/kafka.yml up -d --wait
docker compose -f ../infra/compose/haproxy.yml up -d --wait            # 4 sdm backends behind HAProxy: use 2 as "new version"
docker compose -f ../infra/compose/postgres-shards.yml up -d --wait    # 5501 = region A, 5502 = region B (see Lab 10 of module 15b for the replicator)
sdm proxy --listen :5601 --upstream localhost:5502 --admin :5691 &     # A -> B replication link
```

### Tasks

1. **S6 poison message.** Produce one record that your consumer's deserializer cannot parse (`echo 'garbage' | docker compose -f ../infra/compose/kafka.yml exec -T redpanda rpk topic produce events`). Record how long the partition is blocked, whether the record reaches the DLQ with coordinates, and replay it after a fix.
2. **S10 bad deploy.** Treat backends 3 and 4 as the new version: `curl -XPOST localhost:BACKEND3/__admin/config -d '{"error_rate":0.3}'` (and later `{"fail_mode":"crash_after:100"}` and a latency regression `{"latency_ms":{"dist":"const","mean":800}}`). Measure the affected-user fraction (50% without a canary), then repeat with a 5% canary weight in HAProxy and an automatic rollback script that watches the error ratio and sets the backend to `healthy:false` via `POST /__admin/config`. Record rollback time.
3. **S9 region loss.** Two regions with the replication link through `sdm proxy`; during a write load to A, stop region A (API and DB), promote B (a manual runbook, timed), and measure RTO (first failed probe to SLO restored) and RPO (acknowledged writes in A missing in B; compute from client-side acknowledged ids versus rows in B). When A returns, reconcile and verify no entity was written by both regions.
4. **The rerun.** From your first-run results for all ten scenarios (Labs 8-10), pick every scenario scoring below 70% of its points and rerun only those after fixing; keep both runs.
5. **Report.** Write `RESULTS.md` section "Gauntlet": per scenario hypothesis, TTD/TTM/TTR, data loss, surprise, fix, rerun result; plus a blameless postmortem (`templates/postmortem.md`) for the worst scenario.

### What to measure

Partition stall time and DLQ coordinates (S6); users affected and rollback time (S10); RTO, RPO, dual-written entities (S9); scores per the gauntlet rubric (hypothesis 2, alert 2, impact 2, data 2, fix 2 per scenario).

### Expected observations

* S6: without bounded retries and a DLQ the partition stalls indefinitely; with them, stall under 10 s, DLQ entry has topic, partition and offset.
* S10: no canary: 50% of users affected; 5% canary: 5% affected for as long as detection plus rollback takes (typically under 2 minutes with an automated watcher).
* S9: RPO equals the replication lag times the write rate at the moment of failure (for example 150 ms x 2,000/s = 300 writes); RTO is dominated by detection plus promotion runbook time.
* First-run gauntlet scores are usually 40-65: you should fail at least three scenarios; the second run should pass at 70+.

### Break it

During S9, also fail the link instead of the region (`{"partition": true}` on the proxy) and show both sides accepting writes for the same entity (split brain); then add the epoch-fenced home-region rule and show the second side refuses writes.

### Reflection

1. Which fix generalizes to other scenarios (timeouts, budgets, canaries)? 2. What did you only find because the schedule forced you to run it?

### Cleanup

`kill %1; docker compose ... down -v` for all stacks.

---

## Tool requests

* `sdm run FILE.tsv`: a built-in scenario runner (schedule of timestamped commands emitting JSON lines), replacing the shell script of Lab 2; plus `sdm util timeline --load results/x.json --events timeline.jsonl` computing impact start, TTM and TTR automatically.
* `sdm load http --rps-profile` already exists; add `--report json --percentile-series` so p99 per interval is directly available for knee plots.
* `sdm load tcp --hold N --heartbeat 30s --silent-death 0.3` to hold N idle connections and simulate silent client death for the presence lab.
* `sdm load ws` for the chat gateway labs and reconnect jitter policies.
* `sdm util checksum --by-key-prefix` to produce per-hour, per-country checksums for the reconciliation job.
* IMPLEMENTED: `sdm proxy --fault-schedule FILE` to apply timed faults without an external runner.
* A fault for disk throttling and DNS responses (`sdm dns` stub resolver with TTL and failure modes) so scenarios 3 and 7 need no substitutes.
