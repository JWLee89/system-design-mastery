# Module 12 labs: Observability and operations

Ten labs. Labs 1-8 follow the numbering in `README.md` section 16; labs 9 (logs as wide events, with a cost model) and 10 (saturation, the capacity knee and the low-traffic trap) complete the module. Do lab 1 first; labs 2, 3, 4, 5, 6 and 8 reuse the stack and the reference service from the common setup. Lab 7 is independent after setup.

Every lab has a **falsifiable expectation** and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, Docker VM size and background load. Check the shape and the ratios, then record your exact values in a lab notebook (date, git SHA, commands, seeds, raw numbers, verdict).

Language policy: the exercises are specified by observable behavior (HTTP, the Prometheus text format, PromQL, JSON, shell). **You may implement the instrumented service in any language.** `support/shop.py` is a ~140-line Python 3 (standard library only) *reference* so the labs run out of the box; if you write your own, it must expose the same routes and metric names, and you should reconcile it against `sdm load` exactly as lab 2 does. Nothing in the labs depends on Python except running that file.

---

## 0. Common setup (do once)

```sh
cd system-design-mastery                       # repo root
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
export M12=$PWD/modules/12-observability-and-operations/support
export W=$HOME/sdm-m12                         # YOUR working directory: configs, rules, dashboards, notes (put it under git)
mkdir -p $W/rules $W/dashboards && cp -r $M12/prometheus.yml $M12/alertmanager.yml $M12/grafana $W/
docker info >/dev/null && echo docker ok

# The stack: Prometheus :9090, Grafana :3000 (admin/admin), Jaeger :16686 (OTLP/HTTP :4318), plus Alertmanager :9093.
# m12.yml is a Compose override: it swaps in the lab prometheus.yml (5 s scrape), mounts $W/rules, adds Alertmanager and
# provisions the Grafana datasources (uids `prom` and `jaeger`) and the dashboards in $W/dashboards.
STACK="-f infra/compose/observability.yml -f $M12/m12.yml"
docker compose $STACK up -d

# Helpers (paste into every new shell).
q()  { curl -s 127.0.0.1:9090/api/v1/query --data-urlencode "query=$1" | jq -r '.data.result[] | "\(.metric | tostring)  \(.value[1])"'; }
pt() { docker run --rm -i -v "$PWD":/w -w /w --entrypoint promtool prom/prometheus:v2.53.0 "$@"; }   # promtool without installing it
dep(){ curl -s -XPOST 127.0.0.1:9101/__admin/config -d "$1"; echo; }                               # reconfigure the dependency at runtime

# The dependency (an `sdm backend`) and the service under test.
sdm backend --port 9101 --name dep > $W/dep.log 2>&1 &
PORT=8001 VERSION=2.6 DEP=http://127.0.0.1:9101 python3 $M12/shop.py 2>> $W/shop-8001.log &     # JSON request logs go to stderr
sdm util wait-http http://127.0.0.1:8001/health --timeout 20s
```

Conventions and gotchas:

* **Use `127.0.0.1`, not `localhost`.** On macOS `localhost` can resolve to `::1` first, and the servers listen on IPv4 only; `sdm load` then reports `connect=N` errors.
* The service has three routes: `GET /items/:id` (about 2 ms; `?ms=N` adds N ms of work; ids above 1000 return 404), `POST /orders` (inventory cache check, then one call to the dependency; a dependency error becomes **502**, a dependency timeout over 1 s becomes **502** too; both count as `5xx`), `GET /chain` (5 ms plus an optional downstream call, for lab 6). Env vars: `PORT`, `NAME`, `VERSION`, `DEP`, `DEP_PATH`, `OTLP`, `DROP_TRACE`. `GET /metrics` and `GET /health` are not counted.
* Prometheus runs in a container and scrapes `host.docker.internal:8001` (job `shop`, label `track=stable`) and `:8002` (`track=canary`). Targets that are not running show `down`; that is expected until you start them.
* If you edit `$W/prometheus.yml` and `POST /-/reload` shows no change, wait 5 s (Docker Desktop file-sharing lag) and check with `docker exec sdm-prometheus tail /etc/prometheus/prometheus.yml`. Editors that replace the file (new inode) break the single-file bind mount: edit in place or run `docker compose $STACK restart prometheus`.
* Prometheus rules files must be named `*.rules.yml` (the glob in `prometheus.yml`); promtool test files must not be (use `*.test.yml`).
* Reload after rule or config changes: `curl -s -XPOST 127.0.0.1:9090/-/reload`. Check rules with `pt check rules rules/x.rules.yml` (run from `$W`).
* Every `sdm` call that has randomness passes an explicit `--seed`.

Global cleanup (end of the module or between sessions):

```sh
docker compose $STACK down -v
pkill -f "support/shop.py"; pkill -f "sdm backend"; pkill -f card.py; pkill -f "sdm load"
```

---

## Lab 1: Bring up the stack and read your first series

### Goal

Get Prometheus scraping a service you control, understand `up`, staleness and the scrape-interval floor on `rate()` windows, and see that a down service is observable for free.

### Setup

Common setup above (stack up, `dep` backend on 9101, `shop` on 8001).

### Tasks

1. Open `http://127.0.0.1:9090/targets`. Confirm job `prometheus` is up, job `shop` target `:8001` is up, and `:8002` and the `card` job are down (not started yet). Do the same from the API: `curl -s 127.0.0.1:9090/api/v1/targets | jq -r '.data.activeTargets[] | "\(.labels.job) \(.labels.instance) \(.health)"'`.
2. Open Grafana (`http://127.0.0.1:3000`, admin/admin), Connections > Data sources: both `Prometheus` (uid `prom`) and `Jaeger` should be present, provisioned from `$W/grafana/provisioning`. Press "Save & test" on Prometheus.
3. Generate steady traffic and run the first queries (use `q '...'`):
   ```sh
   sdm load http --url http://127.0.0.1:8001/items/7 --rps 50 --duration 90s --report text > $W/l1.txt &
   q 'up'
   q 'count by (__name__) ({job="shop"})'
   q 'sum(rate(http_requests_total{job="shop"}[30s]))'
   q 'rate(http_requests_total{job="shop"}[4s])'      # window smaller than the scrape interval
   q 'rate(http_requests_total{job="shop"}[15s])'
   q 'sum by (route, code) (rate(http_requests_total{job="shop"}[30s]))'
   ```
4. Compute the **active series count** of the `shop` job and explain it in terms of the cardinality formula (README 3.3): `q 'count({job="shop"})'`. Break it down by metric: `q 'count by (__name__) ({job="shop"})'`.
5. Look at `scrape_duration_seconds{job="shop"}` and `scrape_samples_scraped{job="shop"}`. How big is one scrape in bytes? `curl -s 127.0.0.1:8001/metrics | wc -c`.

### What to measure

Series count per metric; the value of `sum(rate(...[30s]))` against the load generator's `achieved_rps`; `scrape_duration_seconds`.

### Expected observations

* `up{job="shop",instance="host.docker.internal:8001"}` is `1`; `:8002` is `0`.
* `sum(rate(http_requests_total[30s]))` is 50 (within 2%) during the load, and `0` just after (series are pre-registered at zero, so `rate()` returns `0`, not "no data").
* `rate(...[4s])` returns an **empty result** (a 4 s window holds at most one 5 s-spaced sample; `rate` needs two). The `[15s]` form works. The rule from README 4.3: window of at least 4x the scrape interval, so `[20s]` or more here.
* Series for the `shop` job: 3 routes x 3 classes = 9 counter series; histograms 3 routes x (10 finite buckets + `+Inf` + sum + count = 13) = 39 (the `other` route, created for unmatched paths, may add a few); `http_in_flight_requests` 1; `dependency_requests_total` 0-3 (created on first use: the reference service does *not* pre-register these, an instance of the README 3.3 rule 3 gap worth fixing in your own); `build_info` 1; plus the synthetic `up`, `scrape_*` series. Expect roughly 55-70 total.
* `scrape_duration_seconds` 2-30 ms (hardware-dependent); `/metrics` body under 10 KB.

### Break it

Kill the service while load is running: `lsof -tiTCP:8001 -sTCP:LISTEN | xargs kill`. Within one or two scrapes (5-10 s) `up == 0`. At once, `http_requests_total` disappears from instant queries (Prometheus writes staleness markers when a scrape fails). Test `absent(up{job="shop",instance=~".*:8001"} == 1)` returns `1`. Restart the service: its counters restart at 0, and `rate()` must not show a negative spike. Check: `q 'sum(rate(http_requests_total{job="shop"}[1m]))'` stays non-negative.

### Reflection

1. Why is `up` a better liveness signal than a custom heartbeat metric? What does it *not* tell you?
2. A counter reset to 0 at restart. Why does `rate()` handle it, and why would a gauge `requests_per_second` not?
3. After the kill, why did `http_requests_total` vanish from instant queries instead of staying flat at its last value for five minutes (the default lookback)?
4. Your scrape interval is 5 s here. What would a 3-second CPU spike look like in a gauge, and in a counter-derived rate?

### Cleanup

Leave the stack running for labs 2-6, 8. Restart `shop` on 8001 if you killed it.

---

## Lab 2: Instrument a service and reconcile with the load generator

### Goal

Verify the telemetry against ground truth. The standing rule (README section 15): *if the service's numbers disagree with `sdm load`, your instrumentation is wrong, not the service.* Also reproduce two histogram traps from README 3.5 with real data: bucket-boundary error and the average of p99s.

### Setup

Common setup. If you write the service yourself, it must expose exactly: `http_requests_total{route,code}` (counter; `route` is a template, `code` is the class `2xx|4xx|5xx`), `http_request_duration_seconds{route}` (histogram with boundaries `0.005, 0.01, 0.025, 0.05, 0.1, 0.2, 0.3, 0.5, 1, 2.5`), `http_in_flight_requests` (gauge), `dependency_requests_total{dep,outcome}`, `build_info{version}`. Start the canary instance for task 6:

```sh
PORT=8002 NAME=shop-canary VERSION=2.6 DEP=http://127.0.0.1:9101 python3 $M12/shop.py 2>> $W/shop-8002.log &
```

### Tasks

1. Lint the exposition: `curl -s 127.0.0.1:8001/metrics | pt check metrics`. Fix whatever it reports (the reference service should be clean; if you wrote your own, expect "no help text" or naming warnings). Read the raw page and find: the cumulative `le` buckets, `+Inf` equal to `_count`, and the escaping rules.
2. **Counts.** Record the exact server-side total, run the load, record again:
   ```sh
   tot() { curl -s 127.0.0.1:8001/metrics | awk '/^http_requests_total/ {s += $NF} END {print s}'; }
   a=$(tot); sdm load http --url http://127.0.0.1:8001/items/7 --rps 200 --duration 60s --report text | tee $W/l2.txt; b=$(tot)
   echo "server counted $((b - a))"
   ```
3. **Latency.** Immediately afterwards, query the server-side p50 and p99 over the load window and compare with the client-side `latency_ms` line:
   ```sh
   q 'histogram_quantile(0.5,  sum by (le) (increase(http_request_duration_seconds_bucket{job="shop",track="stable"}[60s])))'
   q 'histogram_quantile(0.99, sum by (le) (increase(http_request_duration_seconds_bucket{job="shop",track="stable"}[60s])))'
   ```
4. **Errors.** Make the dependency fail 10% of the time and drive `POST /orders`; compare the load generator's `status` counts with `http_requests_total{code="5xx"}`:
   ```sh
   dep '{"error_rate":0.1}'
   sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 100 --duration 30s --report text | sed -n 2,3p
   q 'sum by (code) (increase(http_requests_total{job="shop",route="/orders",track="stable"}[30s]))'
   dep '{"error_rate":0}'
   ```
5. **Bucket-boundary error.** Every request takes 260 ms (the true latency is about 262 ms), all inside the bucket (0.2, 0.3]:
   ```sh
   sdm load http --url "http://127.0.0.1:8001/items/7?ms=258" --rps 40 --duration 60s --report text | tail -1
   q 'histogram_quantile(0.99, sum by (le) (increase(http_request_duration_seconds_bucket{job="shop",track="stable",route="/items/:id"}[60s])))'
   q 'sum(increase(http_request_duration_seconds_bucket{job="shop",track="stable",route="/items/:id",le="0.3"}[60s])) / sum(increase(http_request_duration_seconds_count{job="shop",track="stable",route="/items/:id"}[60s]))'
   ```
6. **Average of p99s.** Send 98 rps of fast requests to the stable instance and 2 rps of slow (900 ms) requests to the canary, for 90 s. Compute each instance's p99, their average, and the p99 of the union:
   ```sh
   sdm load http --url http://127.0.0.1:8001/items/7 --rps 98 --duration 90s --report text > $W/l2a.txt &
   sdm load http --url "http://127.0.0.1:8002/items/7?ms=898" --rps 2 --duration 90s --report text > $W/l2b.txt &
   wait
   q 'histogram_quantile(0.99, sum by (track, le) (increase(http_request_duration_seconds_bucket{job="shop",route="/items/:id"}[80s])))'
   q 'histogram_quantile(0.99, sum by (le) (increase(http_request_duration_seconds_bucket{job="shop",route="/items/:id"}[80s])))'
   q 'avg(histogram_quantile(0.99, sum by (track, le) (increase(http_request_duration_seconds_bucket{job="shop",route="/items/:id"}[80s]))))'
   ```

### What to measure

Server count versus `sent`; server p50/p99 versus client p50/p99; 5xx count versus the generator's 5xx; the p99 estimate versus the true 260 ms; the three numbers in task 6.

### Expected observations

* Task 2: the server count equals `sent` **exactly** (12,000), because the generator waits for every response. A difference means a counter was incremented in the wrong place (before an early return, say) or a route label fell through to `other`.
* Task 3: the server-side p50 is **1-4 ms lower** than the client's p50 (about 2.5 ms against about 4-5 ms on a laptop), and the server p99 is lower than the client p99 by a similar or larger margin. The gap is connection handling, the accept queue and client scheduling, which an in-process timer cannot see (README 3.5, coordinated omission on the server side). Both are hardware-dependent; the *sign* is not.
* Task 4: about 10% of 3,000 requests are 5xx (270-330); the server's `5xx` count matches the generator's `502` count exactly. `dependency_requests_total{outcome="error"}` matches too.
* Task 5: `histogram_quantile(0.99)` returns **about 0.299 s** (`0.2 + 0.99 x 0.1`) while the true latency is about 0.26 s, a 14% overestimate caused by assuming a uniform spread inside the bucket. The `le="0.3"` ratio is exactly **1**: a boundary at the SLO threshold is exact. This is why README 3.5 says to put a bucket boundary at every SLO threshold.
* Task 6: instance p99s of about 0.01 s (stable) and about 0.99 s (canary: 900 ms lies in (0.5, 1]); their average is about **0.5 s**; the true p99 of the union is about **0.75 s** (2% of requests lie in (0.5, 1], so rank 99% sits halfway through that bucket). Neither the average (0.5) nor either instance's p99 is the number users experienced. Ranges: union p99 0.6-0.9 s depending on exactly how many slow samples landed in the window.

### Break it

Add a label `path` (the raw request path) to `http_requests_total` in your service and run `sdm load` with `--path-file` containing 500 distinct paths (`for i in $(seq 1 500); do echo /items/$i; done > $W/paths.txt`). Watch `count by (__name__) ({job="shop"})` grow, and notice that the 404s above id 1000 create unbounded series too. Revert the change. (Lab 7 quantifies this properly.) The reference service avoids it by labeling with the *template* (`/items/:id`) and mapping unmatched paths to `other`.

### Reflection

1. Which of the discrepancies you saw would a unit test on the metrics page catch, and which only a reconciliation against an external generator?
2. Why is the client-side p99 the better SLI for "users' experience", and what do you lose by measuring only at the load balancer or client?
3. If the top finite bucket were 0.5 s and 5% of requests took 5 s, what would `histogram_quantile(0.99)` return, and what alert would stay silent?
4. In task 6, what changes if you add a third bucket boundary at 0.75 s? at 0.9 s? Which is the better design rule: boundaries near expected percentiles or at SLO thresholds?

### Cleanup

Stop the load. Keep both instances running for lab 3.

---

## Lab 3: Dashboards as code

### Goal

Produce an on-call dashboard from a script under version control, provisioned into Grafana by file, and test it with the 60-second comprehension test (README section 10).

### Setup

Labs 1-2 running. Start from the generator `support/gen_dash_starter.py` (builds the JSON for nine panels: availability SLI, burn rate, traffic, error ratio by route, p50/p90/p99 from aggregated buckets, a latency heatmap, dependency outcomes, in-flight, scrape health; plus a `$track` variable and a deploy annotation).

```sh
cp $M12/gen_dash_starter.py $W/gen_dash.py
python3 $W/gen_dash.py > $W/dashboards/shop-overview.json
sleep 15; curl -s -u admin:admin 'http://127.0.0.1:3000/api/search?query=Shop' | jq '.[] | {uid, title}'
```

Background load for all of this lab (a mix of three routes at two tracks):

```sh
printf '/items/%s\n' $(seq 1 200) > $W/paths.txt
sdm load http --url http://127.0.0.1:8001/ --path-file $W/paths.txt --rps 80 --duration 20m --report text > $W/l3a.txt 2>&1 &
sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 20 --duration 20m --report text > $W/l3b.txt 2>&1 &
sdm load http --url http://127.0.0.1:8002/orders --method POST --rps 5 --duration 20m --report text > $W/l3c.txt 2>&1 &
```

(`--path-file` takes the *path* lines; `--url` supplies host and base.)

### Tasks

1. Open `http://127.0.0.1:3000/d/shop-overview`. Check that every panel shows data, the axes have units, and the availability stat is green.
2. Edit `gen_dash.py` (not the UI) to add: (a) an SLO line at 0.3 s on the latency panel (a threshold or a constant series), (b) a panel for the **mean** latency (`rate(..._sum)/rate(..._count)`) next to p99, and (c) a link from the burn-rate panel to a runbook URL of your choice. Regenerate; Grafana reloads within 10 s.
3. Add a **deploy annotation test**: start a new version on a third port with `VERSION=2.7 PORT=8002` after stopping the canary (`lsof -tiTCP:8002 -sTCP:LISTEN | xargs kill`, then `PORT=8002 NAME=shop-canary VERSION=2.7 DEP=http://127.0.0.1:9101 python3 $M12/shop.py 2>> $W/shop-8002.log &`). A blue annotation for version 2.7 should appear on the time-series panels. The annotation query is `max by (version) (build_info) unless max by (version) (build_info offset 5m)`: explain why it marks the first five minutes of a version.
4. Make the dashboard answer "is it me, a dependency, a resource, or a deploy?" in 60 seconds: perform the **comprehension test** on yourself or a partner. A partner (or a script you did not read) runs one of the faults below without telling you which; you get the overview only, 60 seconds, and must name (i) are users affected, (ii) since when, (iii) which of {this service, dependency, resource, deploy} next.
   ```sh
   dep '{"latency_ms":{"dist":"const","mean":400}}'   # fault A: slow dependency
   dep '{"error_rate":0.05}'                            # fault B: failing dependency
   # fault C: new version regression; restart the canary as VERSION=2.7 (see task 3)
   dep '{"latency_ms":{"dist":"const","mean":0},"error_rate":0}'   # restore
   ```
5. Commit `gen_dash.py` and the generated JSON to your own repo (`git init $W` if needed). The Break it step deletes the Grafana volume and proves the dashboard comes back from git.

### What to measure

Time-to-first-correct-statement in the 60-second test for each fault; panel count (budget 12-20); query cost: Prometheus `prometheus_engine_query_duration_seconds{slice="inner_eval"}` quantile while the dashboard auto-refreshes.

### Expected observations

* Fault A (dependency 400 ms): `POST /orders` latency moves to about 0.4-0.5 s on the percentile panel and the heatmap; **the error ratio stays flat** (the dependency is slow, not failing, and the 1 s client timeout is not reached); `/items` is unaffected. A viewer with only the error panel says "fine"; that is the argument for showing the latency distribution next to errors.
* Fault B (5% dependency errors): the error ratio by route shows `/orders` at about 5% (other routes at 0) and the availability stat turns red (SLO 99.9%). Burn rate on *all* traffic: `/orders` is 25 of the 105 req/s, so errors are `0.05 x 25 = 1.25/s`, the ratio is `1.25/105 = 1.19%`, and burn is `1.19% / 0.1% = 11.9`. Your burn panel should read about 11-12 (below the 14.4 page line: this fault alone would not page the fast rule, it would page the 6x slow rule; say why).
* Fault C (v2.7 canary): a blue deploy annotation; the canary's latency on `POST /orders` rises by about 235-250 ms (a cache miss now costs 240 ms of simulated work versus about 0 on a hit); the heatmap grows a **second band** near 0.25-0.3 s; the canary is 5 of 105 req/s (about 4.8%), so the global p99 rises and the global p50 and mean barely move. Quantify it in your notebook.
* The mean panel is visibly calmer than the p99 in faults A and C: write down by how much (for C, the mean moves by about `0.048 x 240 ms = 12 ms`, while the p99 moves by more than 200 ms).

### Break it

(a) In the Grafana UI, change a panel title in the provisioned dashboard and save: it is refused because file-provisioned dashboards cannot be overwritten from the UI (the repo is the source of truth). (b) `docker compose $STACK down -v && docker compose $STACK up -d`: all Grafana state is gone; wait 15 s and the dashboard is back, from files. (c) Point one panel at a typo'd metric name and note how a panel that shows "No data" is indistinguishable from "nothing is wrong"; add an `absent()`-style panel or a "scrape health" stat as the guard (the starter has one for `up`).

### Reflection

1. Which panels of yours answer a question and drive a decision? Delete any that do not and recount.
2. Why does the availability stat use a **ratio of sums** over `5m` and not an average of per-instance ratios?
3. A heatmap vs percentile lines: describe a failure only the heatmap would show.
4. What does a deploy annotation give you that a `version` label on every series would not, and at what cost in series count?

### Cleanup

Keep the stack for lab 4. Stop the three loads (`pkill -f "sdm load"`).

---

## Lab 4: SLIs, SLOs and multi-window burn-rate alerts, unit-tested

### Goal

Write the SLI and SLO for `shop`, derive burn-rate rules for a 30-day 99.9% SLO, lint them with `promtool`, and unit-test detection time against the theory in README 8.2: a 2% outage (burn 20) pages after about 43 minutes of the 1 h/5 m rule, a 0.7% outage (burn 7) never trips the fast rule but trips the 6 h/30 m rule.

### Setup

```sh
cd $W
# Write rules/shop-slo.rules.yml and rules/shop-slo.test.yml (see tasks). Lint and test with the pt helper.
```

No load is needed: `promtool test rules` replays synthetic series.

### Tasks

1. Write the SLI in words and PromQL. Availability: `good = responses with status class 2xx or 4xx (client mistakes are not our fault)`, `valid = all responses`. In the reference service: `1 - 5xx/all`. Write the latency SLI too: fraction of `/orders` requests faster than 0.3 s, as a ratio of two `increase(...)` terms using the exact `le="0.3"` bucket. State the SLO (99.9% over a rolling 30 days) and compute the budget: `0.001 x 43,200 min = 43.2 min`; in requests at 100 req/s: `0.001 x 100 x 2,592,000 s = 259,200` bad requests.
2. Derive the three thresholds of README 8.2 and check them by arithmetic: burn 14.4 over 1 h consumes `14.4 x 1/720 = 2%`; burn 6 over 6 h consumes `6 x 6/720 = 5%`; burn 1 over 3 d consumes `1 x 72/720 = 10%`. Then derive thresholds for **99.5%** and **99.99%** SLOs (error-ratio thresholds are `burn x (1 - SLO)`: for 99.5% the fast page is `14.4 x 0.005 = 7.2%`; for 99.99% it is `14.4 x 0.0001 = 0.144%`).
3. Write recording rules for the error ratio over 5 m, 30 m, 1 h and 6 h and the two page alerts (long window AND short window), with `severity`, `summary` and `runbook_url` annotations. Lint: `pt check rules rules/shop-slo.rules.yml`.
4. Write a unit test (`promtool test rules`) with synthetic counters at 100 req/s: 60 minutes healthy, then 2% errors. Assert the fast alert is **not** firing at 100 minutes and **is** firing at 110. Find the first minute it fires by bisecting `eval_time`.
5. Write a second test: 8 hours healthy, then 0.7% errors. Assert the fast alert never fires and the slow alert fires late (compute the expected time first: `0.007 x t / 360 min >= 0.006` gives `t = 308 min`).
6. Write a third test with a single error at 1 request per minute (README: the low-traffic trap) and see the fast alert page on one failed request.
7. Reload the real rules into Prometheus (`curl -XPOST 127.0.0.1:9090/-/reload`) and check `http://127.0.0.1:9090/rules`; open the alerts page and confirm all rules are `inactive`.

<details><summary>Reference rules and tests (try first)</summary>

`rules/shop-slo.rules.yml`:

```yaml
groups:
  - name: shop-sli
    interval: 30s
    rules:
      - record: job:http_errors:ratio_rate5m
        expr: sum(rate(http_requests_total{job="shop",code="5xx"}[5m])) / sum(rate(http_requests_total{job="shop"}[5m]))
      - record: job:http_errors:ratio_rate30m
        expr: sum(rate(http_requests_total{job="shop",code="5xx"}[30m])) / sum(rate(http_requests_total{job="shop"}[30m]))
      - record: job:http_errors:ratio_rate1h
        expr: sum(rate(http_requests_total{job="shop",code="5xx"}[1h])) / sum(rate(http_requests_total{job="shop"}[1h]))
      - record: job:http_errors:ratio_rate6h
        expr: sum(rate(http_requests_total{job="shop",code="5xx"}[6h])) / sum(rate(http_requests_total{job="shop"}[6h]))
  - name: shop-burn
    interval: 30s
    rules:
      - alert: ShopErrorBudgetBurnFast
        expr: job:http_errors:ratio_rate1h > (14.4 * 0.001) and job:http_errors:ratio_rate5m > (14.4 * 0.001)
        labels: {severity: page}
        annotations:
          summary: "Burning the 30-day budget at >14.4x (2% of budget in 1 h)"
          runbook_url: "https://runbooks.example/shop/burn-fast"
      - alert: ShopErrorBudgetBurnSlow
        expr: job:http_errors:ratio_rate6h > (6 * 0.001) and job:http_errors:ratio_rate30m > (6 * 0.001)
        labels: {severity: page}
        annotations:
          summary: "Burning the 30-day budget at >6x (5% of budget in 6 h)"
          runbook_url: "https://runbooks.example/shop/burn-slow"
```

`rules/shop-slo.test.yml` (outage test; the other two follow the same shape):

```yaml
rule_files: [shop-slo.rules.yml]
evaluation_interval: 30s
tests:
  - interval: 1m
    input_series:
      # 100 req/s = 6000/min. Healthy for 60 min, then 2% errors (burn 20 against a 99.9% SLO).
      - series: 'http_requests_total{job="shop",code="2xx"}'
        values: '0+6000x60 365880+5880x179'
      - series: 'http_requests_total{job="shop",code="5xx"}'
        values: '0+0x60 120+120x179'
    alert_rule_test:
      - {eval_time: 30m,  alertname: ShopErrorBudgetBurnFast, exp_alerts: []}
      - {eval_time: 100m, alertname: ShopErrorBudgetBurnFast, exp_alerts: []}
      - eval_time: 110m
        alertname: ShopErrorBudgetBurnFast
        exp_alerts:
          - exp_labels: {severity: page}
            exp_annotations:
              summary: "Burning the 30-day budget at >14.4x (2% of budget in 1 h)"
              runbook_url: "https://runbooks.example/shop/burn-fast"
```

Expanding notation `a+bxn` yields `n+1` values, so the second token continues from the first counter value (`60 x 6000 = 360000`, plus one step). The slow test uses `'0+6000x480 2885958+5958x299'` and `'0+0x480 42+42x299'` (0.7% of 6000 is 42). The low-traffic test uses `'0+1x100 100+0x1 100+1x19'` for 2xx and `'0+0x100 1+0x20'` for 5xx.

</details>

### What to measure

First `eval_time` (to the minute) at which each alert fires, versus theory. Run the bisection with a loop: edit `eval_time`, rerun `pt test rules`, a FAILED result for an `exp_alerts: []` assertion means "firing".

### Expected observations

* Fast alert, 2% outage: **silent at 103 min, firing at 104 min**, i.e. **44 minutes after onset** (theory 43.2 min, plus the 30 s evaluation grain and `rate()` extrapolation). Never earlier, though the 5-minute ratio crosses 14.4 within a minute: the long window sets detection time.
* Slow outage (0.7%, burn 7): fast alert silent for all 5 hours; slow alert fires **about 309-310 minutes after onset** (theory 308 min). Note the test needs at least 6 hours of history before onset: with a shorter history `rate()` over a 6 h range divides by the data that exists, so the ratio is inflated and the alert fires early. That is not a bug in the alert; it is why you must give tests a long enough prefix.
* Low-traffic: one failed request in a stream of 1 per minute pages the fast rule (1 of 60 requests in an hour is 1.67%, burn 16.7, and 1 of 5 in five minutes is 20%). Firing lasts a few minutes only, until the error leaves the 5 minute window.

### Break it

**Remove the short window** (delete `and job:http_errors:ratio_rate5m > ...` from the fast alert) and replay an incident that *ends*: 60 minutes healthy, 30 minutes of 5% errors (burn 50), then healthy again (series: 2xx `'0+6000x60 365700+5700x30 536700+6000x60'`, 5xx `'0+0x60 300+300x29 9000+0x60'`). Assert the alert is resolved at 100 min. With the short window it resolves at about **94 min** (4 minutes after the outage ends). Without it, the 1 h ratio stays above the threshold until the errors age out of the window and the alert keeps firing until about **133 min**, **43 minutes after recovery**: a false page for the rest of the long window. Record both resolve times.

### Reflection

1. Why is the short window 1/12 of the long window? What happens to precision and reset time if it is 1/2? if it is 1/100?
2. At 99.99% the page threshold on error ratio is 0.144%. At 10 req/s how many failed requests per 5 minutes is that, and is the alert statistically meaningful? (3,000 requests per 5 min; 0.144% is 4.3 failures.)
3. Why page on *budget burn* and not on a static `error_ratio > 0.1% for 5m`? Construct one incident each where the static rule is too noisy and too slow.
4. An error-budget policy says "freeze launches when the budget is exhausted." What does the 99.9% budget (43.2 minutes per 30 days) imply for a team that deploys 20 times a week with a 1% bad-deploy rate and 10 minutes to roll back?

### Cleanup

Keep `$W/rules/shop-slo.*` (the project builds on them); if you reloaded them they stay active in Prometheus.

---

## Lab 5: Fault injection and alert tuning (replay an incident in minutes)

### Goal

Watch burn-rate alerts fire on a real incident, measure detection time, false positives and reset time, and compare against a naive threshold alert. Production windows take hours, so this lab uses a **12x time-compressed** copy of the rules (1 h to 5 m, 5 m to 30 s, 6 h to 30 m, 30 m to 3 m) with the same burn thresholds. Same math, 12x faster.

### Setup

```sh
cat > $W/rules/lab-burn.rules.yml <<'EOF'
groups:
  - name: shop-lab
    interval: 15s
    rules:
      - {record: "job:http_errors:ratio_rate30s", expr: 'sum(rate(http_requests_total{job="shop",code="5xx"}[30s])) / sum(rate(http_requests_total{job="shop"}[30s]))'}
      - {record: "job:http_errors:ratio_rate1m",  expr: 'sum(rate(http_requests_total{job="shop",code="5xx"}[1m])) / sum(rate(http_requests_total{job="shop"}[1m]))'}
      - {record: "job:http_errors:ratio_rate3m",  expr: 'sum(rate(http_requests_total{job="shop",code="5xx"}[3m])) / sum(rate(http_requests_total{job="shop"}[3m]))'}
      - {record: "job:http_errors:ratio_rate5m",  expr: 'sum(rate(http_requests_total{job="shop",code="5xx"}[5m])) / sum(rate(http_requests_total{job="shop"}[5m]))'}
      - {record: "job:http_errors:ratio_rate30m", expr: 'sum(rate(http_requests_total{job="shop",code="5xx"}[30m])) / sum(rate(http_requests_total{job="shop"}[30m]))'}
      - alert: LabBurnFast
        expr: job:http_errors:ratio_rate5m > (14.4 * 0.001) and job:http_errors:ratio_rate30s > (14.4 * 0.001)
        labels: {severity: page}
      - alert: LabBurnSlow
        expr: job:http_errors:ratio_rate30m > (6 * 0.001) and job:http_errors:ratio_rate3m > (6 * 0.001)
        labels: {severity: page}
      - alert: LabNaiveErrors      # the thing most teams write first
        expr: job:http_errors:ratio_rate1m > 0.001
        for: 1m
        labels: {severity: page}
EOF
(cd $W && pt check rules rules/lab-burn.rules.yml) && curl -s -XPOST 127.0.0.1:9090/-/reload
mv $W/rules/shop-slo.rules.yml $W/shop-slo.rules.yml.off 2>/dev/null     # keep the production-window rules out of the way this lab
curl -s -XPOST 127.0.0.1:9090/-/reload
```

Scripts (the fault timeline and an alert watcher that prints a line every 5 s):

```sh
cat > $W/watch.sh <<'EOF'
#!/bin/sh
while :; do
  echo "$(date +%T) $(curl -s 127.0.0.1:9090/api/v1/alerts | jq -r '[.data.alerts[] | "\(.labels.alertname):\(.state)"] | join(" ")')"
  sleep 5
done
EOF
cat > $W/incident.sh <<'EOF'
#!/bin/sh
# Scenario A: 2% errors for 8 min (burn 20).  Scenario B: 5% errors for 60 s (a blip).  100 rps throughout.
inj() { curl -s -XPOST 127.0.0.1:9101/__admin/config -d "{\"error_rate\":$1}" >/dev/null; echo "$(date +%T) INJECT error_rate=$1"; }
sleep 120;  inj 0.02; sleep 480; inj 0      # A (start it 35+ min after the load starts, see task 1)
sleep ${GAP:-300}; inj 0.05; sleep 60;  inj 0      # B (GAP=2100 isolates B from A)
sleep 330;  echo "$(date +%T) END"
EOF
chmod +x $W/watch.sh $W/incident.sh
```

### Tasks

1. **Start the load first and let it run at least 35 minutes before you run `incident.sh`** (leave the lab 3 and lab 4 loads on, or accept the warm-up artifact described below). In terminal 1: `sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 100 --duration 70m --report text > $W/l5.txt` (the load must outlast the incident script by a margin). In terminal 2: `$W/watch.sh | tee $W/alerts.log`. In terminal 3: `$W/incident.sh | tee $W/incident.log`. The incident script itself takes about 22 minutes (2 min baseline, 8 min scenario A, 5 min recovery, 1 min scenario B, 5.5 min tail); with the 35-minute warm-up plan for about an hour. Keep Grafana open on the overview dashboard.
2. For scenario A, compute from the logs: **time to detect** (INJECT timestamp to first `LabBurnFast:firing`), the same for `LabNaiveErrors` and for `LabBurnSlow`, and **reset time** (the `inj 0` line to the last firing line of each).
3. For scenario B (the blip), record which alerts fired.
4. Tabulate for the two rules over the two scenarios: detection time, precision (pages that corresponded to a real incident / pages), recall (real incidents paged / real incidents), reset time. Scenario A is a real incident (burn 20 for 8 lab minutes, which is 96 minutes of production time and `20 x 96/60 / 720 = 4.4%` of a 30-day budget). Decide whether B is "real" given its cost: 5% errors (burn 50) for 60 lab seconds is 12 production minutes, `50 x 12/60 / 720 = 1.4%` of the budget. State your policy and defend it with that number.
5. Change `LabBurnFast`'s threshold to 6 and re-run *only scenario B* (shorten the incident script) to see the precision/detection trade-off. Then restore 14.4.
6. (Optional, 40 minutes) Scenario C, a slow burn: 0.8% errors (burn 8) for 40 minutes; only `LabBurnSlow` should page. Expected detection `0.008 x t / 30 >= 0.006` gives `t = 22.5 min`.

### What to measure

Per alert and scenario: timestamps of first firing and of last firing; Grafana's burn-rate panel against the alert time.

### Expected observations (hardware-dependent only through scheduling jitter; these are timers)

* Scenario A, `LabBurnFast`: fires about **3.5-4.2 minutes** after the injection (theory `14.4/20 x 5 min = 3.6 min`, plus up to 15 s of evaluation grain and 5 s of scrape; one reference run: 3 min 39 s).
* `LabNaiveErrors`: fires about **1.0-1.5 minutes** after (the 1 m `for` plus the window fill; reference run 1 min 10 s). It is *faster* than the burn rule: the naive rule's one virtue, bought with scenario B's false positive.
* `LabBurnSlow`: in the reference run it fired **55 seconds** after the injection, far earlier than the theory (`0.02 x t/30 min >= 0.006` gives 9 min). That is the warm-up artifact of lab 4: only 2 minutes of healthy history existed, so `rate()` over the 30-minute window divided by the 2-10 minutes of data present. If you start the load 35 minutes or more before the injection, it fires at about 9 minutes instead. Record which one you saw and why.
* Reset, reference run (outage ended at +8:01): `LabNaiveErrors` cleared 1 min 11 s later (its 1 m window); `LabBurnSlow` cleared 2 min 12 s later (3 m window); `LabBurnFast` had already cleared by the time the injection ended. The last point is noise, not luck: a 30-second window at 100 req/s holds only 3,000 requests, so a true 2% ratio has a standard deviation of `sqrt(0.02 x 0.98/3000) = 0.26` percentage points, and the 1.44% threshold is only 2.1 sigma below 2%. At this traffic the short window can dip below the line and make the alert flap once in a while. Expect either a clean clear within **0-60 seconds** of the end or one flap during the incident; if you see a flap, record it and say what traffic level or window length would remove it.
* Scenario B (the blip, 5% for 60 s): **`LabBurnFast` stays silent** (5% for 1 of 5 minutes gives a 5 m ratio of 1%, burn 10, below 14.4). **`LabNaiveErrors` pages** (reference run: pending 12 s after the start, firing 68 s after, cleared 69 s after the end): a false positive by most policies. With the threshold lowered to 6, `LabBurnFast` pages on the blip (burn 10 is above 6): you have traded precision for recall.
* `LabBurnSlow` also fired during B in the reference run, and that is *correct*, not noise: B came 5 minutes after A, so the 30-minute window still held A's errors (`0.02 x 8/30 = 0.53%` from A plus `0.05 x 1/30 = 0.17%` from B is 0.7%, above 0.6%) and the 3-minute window was at `0.05 x 1/3 = 1.7%`. Budget really was being spent at a worrying aggregate rate. To judge B *alone*, run it at least 35 minutes after A (set `GAP` in `incident.sh`).
* All of this should match the compressed arithmetic in README 8.2 within the grain of the scrape and evaluation intervals. If detection is much slower, check that `rate()` windows hold at least 4 scrapes and that `up == 1`.

### Break it

(a) Stop the shop service during the incident (`lsof -tiTCP:8001 -sTCP:LISTEN | xargs kill`) and notice that **no burn alert fires** (no traffic means no ratio, and an `absent`/`up` alert is missing from this rule set). Add `up{job="shop"} == 0 for 30s` (or `absent(...)`) as a rule and repeat. (b) Rename the `code` label value in the rule to `500` and note that the alert silently never fires: `promtool test rules` against *your real metric names* is the guard. (c) Point Alertmanager's `group_by` at `[instance]` and fire both alerts: count notifications in `http://127.0.0.1:9093`.

### Reflection

1. Which false positive did the naive rule give you, and what would it cost an on-call over a quarter if blips like B happen twice a day?
2. Write the decision rule that makes B a ticket and A a page. Is it a burn-rate threshold, a duration, or both?
3. The naive rule detected A about two minutes before the burn rule. What would you give up to get that speed, and could `LabBurnFast` be made faster without changing precision?
4. Production windows are 12x longer. What changes about reset time and about the number of pages per incident?

### Cleanup

Restore production-window rules if you want them: `mv $W/shop-slo.rules.yml.off $W/rules/shop-slo.rules.yml; rm $W/rules/lab-burn.rules.yml` then reload. `dep '{"error_rate":0}'`.

---

## Lab 6: Distributed tracing: propagate `traceparent` and break it

### Goal

Follow one request through three hops in Jaeger, see exactly what a W3C `traceparent` header does, and then break propagation on one hop and observe the orphaned trace.

### Setup

Jaeger is already in the stack. Start a 3-hop chain A (8031) to B (8011) to C (8021), each exporting spans over OTLP/HTTP JSON to Jaeger:

```sh
OT=http://127.0.0.1:4318
PORT=8021 NAME=svc-c OTLP=$OT python3 $M12/shop.py 2>> $W/c.log &
PORT=8011 NAME=svc-b OTLP=$OT DEP=http://127.0.0.1:8021 DEP_PATH=/chain python3 $M12/shop.py 2>> $W/b.log &
PORT=8031 NAME=svc-a OTLP=$OT DEP=http://127.0.0.1:8011 DEP_PATH=/chain python3 $M12/shop.py 2>> $W/a.log &
sdm util wait-http http://127.0.0.1:8031/health --timeout 20s
```

If you write your own service for this lab: read `traceparent`; if it is absent or malformed start a new trace; always forward a header with the same trace id and **your own** span id as the parent id; export a server span and a client span per hop. Spans are exported as OTLP JSON: `traceId` is 32 lowercase hex characters, `spanId` is 16, times are `startTimeUnixNano`/`endTimeUnixNano` as strings.

### Tasks

1. `curl -si http://127.0.0.1:8031/chain` and note the `X-Trace-Id` response header (the correlation key you would put in a support ticket). Wait 2 s, then fetch it:
   ```sh
   T=<the trace id>
   curl -s http://127.0.0.1:16686/api/traces/$T | jq -r '.data[0].spans[] | "\(.spanID) parent=\(.references[0].spanID // "-") \(.operationName) \(.duration)us"'
   ```
   Draw the tree. You should see five spans: three server spans (`GET /chain`), two client spans (`GET downstream`), each client span the parent of the next server span. Open the same trace in the UI: `http://127.0.0.1:16686/trace/<T>`.
2. **Propagate by hand.** Choose your own ids and call A with a header you wrote: `curl -s -H "traceparent: 00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01" http://127.0.0.1:8031/chain`. Fetch trace `0af7651916cd43dd8448eb211c80319c`. Observe that svc-a's server span has parent `b7ad6b7169203331`, which does not exist in Jaeger (you were the caller), and that every other id is fresh.
3. **Malformed header.** Send `-H "traceparent: garbage"`. The service must return 200 and start a new trace (README 6.1: a receiver that cannot parse starts a new trace; it never fails the request).
4. **Write a span with curl.** Post one span of your own to the collector and find it in Jaeger:
   ```sh
   now=$(python3 -c 'import time;print(time.time_ns())')
   curl -s -XPOST http://127.0.0.1:4318/v1/traces -H 'Content-Type: application/json' -d '{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"manual"}}]},"scopeSpans":[{"spans":[{"traceId":"11111111111111111111111111111111","spanId":"2222222222222222","name":"hand-written","kind":1,"startTimeUnixNano":"'$now'","endTimeUnixNano":"'$((now+5000000))'"}]}]}]}'
   curl -s 'http://127.0.0.1:16686/api/traces?service=manual' | jq '.data | length'
   ```
5. Count what you generate. Define `cnt() { curl -s "http://127.0.0.1:16686/api/traces?service=$1&limit=1000" | jq '.data | length'; }` and `joined() { curl -s "http://127.0.0.1:16686/api/traces?service=svc-c&limit=100" | jq '[.data[] | select([.processes[].serviceName] | index("svc-a"))] | length'; }`. Record `cnt svc-a`, `cnt svc-c`, send 100 requests to A (`for i in $(seq 100); do curl -s -o /dev/null http://127.0.0.1:8031/chain; done`), wait 3 s and count again; use the **difference**. `joined` reports how many of the latest 100 `svc-c` traces also contain a `svc-a` span.
6. Compute **unaccounted self time** for one trace: the server span's duration minus the sum of its client child's duration (that is the service's own work plus queueing). Which hop has the largest self time and why?
7. Repeat the whole chain with `DROP_TRACE=1` on svc-b (stop it with `lsof -tiTCP:8011 -sTCP:LISTEN | xargs kill`, restart with the extra variable).

### What to measure

Spans per trace; traces per request; parent/child references; the self time per hop.

### Expected observations

* Task 1: one trace, 5 spans, three services (`svc-a`, `svc-b`, `svc-c`), strictly nested: A server > A client > B server > B client > C server. The total duration is about 15-40 ms once warm (the very first request is slower; 3 x 5 ms of work plus three HTTP hops; hardware-dependent); per-hop self time about 5-10 ms.
* Task 2: the trace id you chose is retained end to end. The A-server span shows a **missing parent** warning or a parent reference to a span that does not exist.
* Task 3: HTTP 200, a fresh trace id in `X-Trace-Id`.
* Task 4: `manual` appears in the service list and returns 1 trace.
* Task 5: the difference is **100 traces** for `svc-a` and 100 for `svc-c`, and `joined` returns **100**: every `svc-c` trace also contains `svc-a` spans.
* Task 7 (broken): the trace for a request now has **4 spans** (A server, A client, B server, B client) and C's server span is a **separate one-span trace** with its own trace id. The per-service counts look the same (`svc-a` +100, `svc-c` +100, so counts alone do not reveal the break) but `joined` drops from 100 to **0**: **2 traces per request instead of 1**, and `svc-c` spans are roots.

### Break it

Task 7 is the break. Quantify it: **traces per request** went from 1 to 2 and `joined` fell from 100% to 0%. A production alert needs a signal that does not require comparing services by hand: for a non-edge service, the fraction of its server spans that have **no parent** (healthy: near 0%; here 100%). Compute it from the Jaeger API: for the last 100 `svc-c` traces, the fraction whose root span (the span with no references) is a `svc-c` span.

### Reflection

1. Which hop owns fixing the break: the caller that dropped the header or the callee? How would a gateway or service mesh that strips unknown headers cause the same symptom?
2. A queue sits between B and C. What must travel in the message envelope to keep the trace connected, and what span *kind* and *link* semantics apply to a batch consumer?
3. The service ignores the `sampled` flag. If A decided "unsampled", what should B and C do, and what does it cost to still propagate the header?
4. At 5,000 req/s, 12 spans per request, 500 B per span: how many GB/day if you keep everything, and which sampling policy would you choose for errors versus the rest? (README 6.2: about 2.6 TB/day.)

### Cleanup

`lsof -tiTCP:8031,8011,8021 -sTCP:LISTEN | xargs kill`

---

## Lab 7: Cardinality explosion

### Goal

Cause a cardinality explosion on purpose, measure series count and memory growth against the formula of README 3.3, diagnose it with the TSDB status API, and fix it two ways (a defensive limit at the scrape, a fix at the source).

### Setup

A separate exporter, `support/card.py`, emits one histogram labeled by `user_id` for `USERS` users: 11 finite buckets + `+Inf` + `_sum` + `_count` = 14 series per user. The `card` job in `$W/prometheus.yml` scrapes it every 15 s.

```sh
q 'prometheus_tsdb_head_series'                      # baseline, write it down
q 'process_resident_memory_bytes{job="prometheus"}'  # baseline RSS
```

### Tasks

1. Predict: for `USERS=5000` the new series count is `5000 x 14 = 70,000`, and with the planning figure of 3-8 KB per series in README 3.3 you expect 210-560 MB more RSS. Write your prediction (and your reasoning on whether Docker-on-laptop will be above or below the planning range).
2. Start the exporter: `USERS=5000 python3 $M12/card.py &`. After about 60 s (4 scrapes) record the head series count, RSS, `scrape_samples_scraped{job="card"}` and the size of one scrape (`curl -s 127.0.0.1:8099 | wc -c`).
3. Diagnose it as an on-call would, **without knowing which job is guilty**:
   ```sh
   curl -s 127.0.0.1:9090/api/v1/status/tsdb | jq '.data.seriesCountByMetricName[:3], .data.labelValueCountByLabelName[:3]'
   q 'topk(3, scrape_samples_scraped)'
   ```
4. Look at query cost: `q 'count(lab_request_duration_seconds_bucket)'` and time `histogram_quantile(0.99, sum by (le)(rate(lab_request_duration_seconds_bucket[1m])))` with `time curl ...`.
5. **Defense 1: `sample_limit`.** Uncomment `sample_limit: 20000` on the `card` job in `$W/prometheus.yml` and reload. Check the target.
6. **Defense 2: the fix at the source.** Stop the exporter and restart it with `BOUNDED=1` (no `user_id` label). Comment the `sample_limit` out and reload. Check the series count.
7. Compute the cost of getting this wrong with the README's own example: 2 million users x 40 routes x 5 status classes x 14 series. Compare with what a single 16 GB Prometheus can hold at 3-8 KB per series.

### What to measure

`prometheus_tsdb_head_series`, RSS delta per series (bytes), scrape size, scrape duration and query latency before and after.

### Expected observations

* Series: **+70,000 exactly** (5000 users x 14); `seriesCountByMetricName` leads with `lab_request_duration_seconds_bucket` at 60,000 (5000 x 12) and `labelValueCountByLabelName` shows `user_id` at 5,000.
* RSS: about **+100-250 MB** on a laptop with Docker (about 1.5-3.5 KB per series; below the README's 3-8 KB planning range, which also covers query load and churn; the *linear* scaling is the point). Hardware- and version-dependent: report your own bytes per series.
* One scrape is about 5-6 MB (70,000 lines of about 80 B); `scrape_duration_seconds` rises from milliseconds to 100 ms-1 s; the 99th-percentile query over the huge metric takes noticeably longer (tens to hundreds of ms rather than a few ms).
* With `sample_limit: 20000`: the target flips to `down` with `lastError: "sample limit exceeded"`, `up{job="card"} == 0` (an alertable signal, and the rest of the server is protected); no new series are ingested from it.
* With `BOUNDED=1`: the new job contributes **14 series**. `prometheus_tsdb_head_series` falls back only slowly because the 70,000 stale series stay in the in-memory head until the head is compacted (hours); `docker compose $STACK down -v` resets it. Do not expect an immediate drop.
* README example: 2,000,000 x 40 x 5 x 14 = 5.6 billion series (before the "not all combinations occur" discount); even at one thousandth of that, 5.6 million series x 3-8 KB is 17-45 GB. The fix is never "buy RAM".

### Break it

The experiment is the break. Extend it: set `USERS=40000` (560,000 series, a 45 MB scrape) with the `sample_limit` *removed* and watch Prometheus; if your Docker VM has under 4 GB it may be OOM-killed (`docker inspect sdm-prometheus --format '{{.State.OOMKilled}}'`). Note what is lost: your **alerting pipeline went down with the cardinality bug**, exactly the "monitoring down during the incident" failure in README section 15. (Skip this step on a small VM.)

### Reflection

1. Why did the exporter author think adding `user_id` was reasonable? What question were they trying to answer, and which signal type (event, trace, log) should answer it?
2. `sample_limit` makes one target fail loudly. What is the blast radius if you do not set it, and why is the *scrape fails* behavior better than *silently truncating*?
3. Why is "drop the label with `metric_relabel_configs: labeldrop`" a poor fix here? (Hint: the post-drop series collide.)
4. Write a CI check that would have caught this before it shipped (inputs: the `/metrics` page of a test run under a synthetic load with 1,000 distinct users).

### Cleanup

`pkill -f card.py`; `docker compose $STACK down -v` (clears the head) and bring the stack back up for lab 8 if you need it.

---

## Lab 8: Find a seeded regression using only dashboards and traces

### Goal

Practice the bisection of README section 13: *when, how bad and for whom, which slice, which dependency, slow-vs-fast diff, hypothesis, verify*. A script seeds one of three faults at random and seals the answer; you diagnose from telemetry only and time yourself.

### Setup

Stack up, the dashboard from lab 3 provisioned, and both tracks instrumented for tracing:

```sh
lsof -tiTCP:8001,8002 -sTCP:LISTEN | xargs kill 2>/dev/null; sleep 1
OT=http://127.0.0.1:4318
PORT=8001 NAME=shop VERSION=2.6 DEP=http://127.0.0.1:9101 OTLP=$OT python3 $M12/shop.py 2>> $W/shop-8001.log &
PORT=8002 NAME=shop-canary VERSION=2.6 DEP=http://127.0.0.1:9101 OTLP=$OT python3 $M12/shop.py 2>> $W/shop-8002.log &
cat > $W/seed.sh <<'EOF'
#!/bin/sh
# Seeds one fault at random and writes the sealed answer (base64) to $W/sealed.txt. Do not read it until you have a diagnosis.
M12=$1; W=$2; OT=http://127.0.0.1:4318
dep(){ curl -s -XPOST 127.0.0.1:9101/__admin/config -d "$1" >/dev/null; }
dep '{"latency_ms":{"dist":"const","mean":0},"error_rate":0}'
lsof -tiTCP:8002 -sTCP:LISTEN | xargs kill 2>/dev/null; sleep 1
case $(awk 'BEGIN{srand(); print int(rand()*3)}') in
  0) V=2.7; F="canary v2.7 cache-key bug: POST /orders on track=canary, span cache.hit=false, +210..250 ms";;
  1) V=2.6; dep '{"latency_ms":{"dist":"const","mean":250}}'; F="dependency slowed 250 ms: POST /orders on all tracks, client span 'GET downstream' is the long one, GET /items unaffected";;
  2) V=2.6; F="slow path: ~5% of GET /items/:id take +250 ms, no dependency involved"
     sdm load http --url http://127.0.0.1:8001/ --path-file $W/paths-slowmix.txt --rps 20 --duration 20m --report text > $W/l8d.txt 2>&1 &;;
esac
echo "$F" | base64 > $W/sealed.txt
PORT=8002 NAME=shop-canary VERSION=$V DEP=http://127.0.0.1:9101 OTLP=$OT python3 $M12/shop.py 2>> $W/shop-8002.log &
echo "$V" > $W/.v
echo "seeded; start your clock."
EOF
chmod +x $W/seed.sh
```

Traffic (run these three before seeding; the fault shows in the *slices*, not in the totals):

```sh
printf '/items/%s\n' $(seq 1 200) > $W/paths.txt
(for i in $(seq 1 200); do echo "/items/$i"; done; for i in $(seq 1 50); do echo "/items/$i?ms=250"; done) > $W/paths-slowmix.txt   # read by seed.sh if fault 3 is drawn
sdm load http --url http://127.0.0.1:8001/ --path-file $W/paths.txt --rps 70 --duration 25m --report text > $W/l8a.txt 2>&1 &
sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 25 --duration 25m --report text > $W/l8b.txt 2>&1 &
sdm load http --url http://127.0.0.1:8002/orders --method POST --rps 10 --duration 25m --report text > $W/l8c.txt 2>&1 &
```

`seed.sh` starts its own extra load for fault 3, so the whole exercise is blind and self-contained. The load generators keep running for 25 minutes; if your diagnosis takes longer, restart them.

### Tasks

1. Let the steady state run 5 minutes (you need a "before"). Run `$W/seed.sh $M12 $W`. The fault begins immediately.
2. Start a stopwatch. Using **only** Grafana (overview dashboard), Prometheus queries and Jaeger (no `sealed.txt`, no log greps of the source), write a bisection log with one line per step: *question, query or view, answer, what it ruled out.*
3. Reach a diagnosis in the form: *onset time, affected slice (route, track, version), which dependency or span, the mechanism, the mitigation.*
4. Apply the mitigation (kill the canary; reset the dependency with `dep '{"latency_ms":{"dist":"const","mean":0}}'`; stop the slow-mix load) and **verify it using the instrument that detected the problem**.
5. Only now `base64 -d < $W/sealed.txt` and score yourself. Repeat twice more (random each time) and plot time-to-diagnosis.

### What to measure

Time to first correct slice; time to correct mechanism; number of wrong hypotheses; whether you reached the mitigation before the root cause.

### Expected observations

* Fault 1 (canary bug): the canary carries 10 of 105 req/s (9.5%), so the **global p99 jumps** (to about 0.25 s) while the global p50 does not move; slicing by `track` isolates it: `track=canary` on `POST /orders` shows p50 and p99 about **+235-250 ms**; the heatmap shows a new mode near 0.25-0.3 s; slow traces carry `cache.hit=false` on every request and fast ones (stable track) carry `true` after warmup; the `build_info` annotation sits at the onset. Mitigation: kill the canary.
* Fault 2 (dependency, 250 ms): **all tracks** and only `/orders` slow by about 250 ms; `/items` untouched; the `dependency_requests_total` outcomes stay `ok`, so error panels stay green; in a slow trace the `GET downstream` client span is about 250 ms while the *server* span on the dependency side is not instrumented (a blind spot to note). Mitigation: reset the dependency (in real life: fail over or degrade).
* Fault 3 (slow path): only `/items/:id` is slow, for about **5% of its requests** (`20 x 0.2 = 4` slow req/s of about 90), so its p50 is unchanged and its p99 jumps to about 250-260 ms; the heatmap shows a second band; traces show no downstream span at all and self time dominates. Overall error ratio: flat.
* A diagnosis in 5-10 minutes is a good first run; under 3 minutes after practice. Record yours. Someone who stares at CPU graphs will not find any of the three, because none is a resource problem.

### Break it

Re-run once with the dashboard's `$track` variable removed and no heatmap (comment out those panels in `gen_dash.py`). Time-to-diagnosis for fault 1 and fault 3 should get much worse: this is the measured value of the panels you chose to build.

### Reflection

1. Which single panel would have shortened your slowest diagnosis, and why was it not on the dashboard?
2. In fault 1 the canary had 9.5% of traffic, so the global p99 moved. If it had 0.5% of traffic the global p99 would not move at all. How would you catch that regression? (Hint: compare canary and baseline, README 12.1, and mind the sample size at low traffic.)
3. Why mitigate before diagnosing in fault 1 and 2, and what evidence would you capture first?
4. List the constant-valued modes you know (about 40 ms, 200 ms, 1 s) and say which latency histogram shape each would show.

### Cleanup

`lsof -tiTCP:8002 -sTCP:LISTEN | xargs kill; dep '{"latency_ms":{"dist":"const","mean":0},"error_rate":0}'; pkill -f "sdm load"`; delete `$W/sealed.txt`.

---

## Lab 9: Logs as wide events, and what they cost

### Goal

Use the service's one-line-per-request JSON log as a wide event store: answer slicing questions with `jq`, reconcile it against metrics, measure the byte cost, and test a sampling policy that keeps all errors and slow requests but 1% of the rest, including reweighting so aggregates stay honest.

### Setup

```sh
lsof -tiTCP:8001 -sTCP:LISTEN | xargs kill 2>/dev/null; sleep 1
PORT=8001 VERSION=2.6 DEP=http://127.0.0.1:9101 python3 $M12/shop.py 2> $W/events.log &     # JSON events go to a file
sdm util wait-http http://127.0.0.1:8001/health --timeout 20s
printf '/items/%s\n' $(seq 1 200) > $W/paths.txt
dep '{"latency_ms":{"dist":"const","mean":0},"error_rate":0.02}'
sdm load http --url http://127.0.0.1:8001/ --path-file $W/paths.txt --rps 150 --duration 300s --report text > /dev/null &
sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 50 --duration 300s --report text > /dev/null &
wait
wc -l $W/events.log; head -2 $W/events.log
```

You need `jq`. The run produces 45,000 `/items` and 15,000 `/orders` events in 5 minutes.

### Tasks

1. **Slice.** Compute, from the log alone, per route: count, 5xx count, p50 and p99 duration. Use `jq -s 'group_by(.route) | ...'` and for percentiles pipe `jq -r 'select(.route=="/orders") | .duration_ms'` into `sdm util histogram -`.
2. **Reconcile with metrics.** The count of log lines per route and class must equal the counters (`increase(http_requests_total[...])`, or take the counter value from `curl /metrics` since the process started). Explain any difference.
3. **Cost model.** Measure bytes per line: `wc -c < $W/events.log` divided by `wc -l`. Project to 10,000 req/s for a day, and price it at $0.10-$1 per GB ingested.
4. **Sampling policy.** Keep every event with `status >= 500` or `duration_ms >= 100`, plus a deterministic 3/256 (about 1.2%) of the rest chosen by the first two hex digits of `trace_id` (so all services keeping or dropping a trace agree). Implement it as a `jq` filter, add `sample_rate` to each kept event (1 for kept-always, 256/3 for the boring sampled ones) and compute the **reweighted** per-route counts: `sum(weight)`. Compare with the true counts from task 2.
5. **Join with the metric.** Using `trace_id` from a 5xx log line, fetch the log lines for the same id and (if you ran lab 6 setup with `OTLP` on this instance) the trace.
6. **PII check.** Append a redaction test: grep the log for any `@`, `Bearer`, card-number-like digits (`[0-9]{13,16}`), and request bodies. The reference service logs none; list which fields of a real service you would need to allow-list.

### What to measure

Per-route counts and percentiles from logs versus metrics; bytes per event; kept fraction; error of the reweighted estimate.

### Expected observations

* Log-derived counts equal the metric counters exactly (same increments, same process lifetime). The percentiles from `duration_ms` are exact to the log's 0.01 ms resolution; the histogram-derived p99 from the metrics is coarser (bucket interpolation, lab 2) and the log-derived p99 is the better number when you have the log.
* Event size: about **220-260 bytes** per line for this schema (reference run: 231 B average; measure yours). At 10,000 req/s and 230 B: `10,000 x 86,400 x 230 B` = 199 GB/day, so $20-$200 per day at $0.10-$1 per GB, about $0.6k-$6k per month for one service, and real services log more fields (README section 5 arithmetic).
* Sampling keeps: all of the ~2% errors (about 300 of the 15,000 `/orders`), anything at least 100 ms (few, on an idle laptop), and 3/256 (1.17%) of the other ~59,700 events (about 700). Total kept is about **1,000 of 60,000 lines (1.5-2%)**, a 50-60x volume cut with every error preserved. Reweighted counts: `/items` within about **5%** of 45,000 (one-sigma `1/sqrt(525)` = 4.4%), `/orders` within about **8%** of 15,000 (the 300 errors are exact; the ~170 sampled successes carry one-sigma 7.6% of the 14,700 they stand for). Treat 2 sigma (about 10% and 15%) as the acceptance bound. The trace-id hash is uniform, so the error is noise, not bias.
* Dropping the sampled 1.2% *without* reweighting under-counts the successful requests by about 85x, which makes "request rate from logs" meaningless. That is what the weight is for.

### Break it

Make the sampling decision per line at random (`rand() < 0.012`) rather than per trace id, and then try to reconstruct "all log lines of this trace": you get 1.2% of them per service, so most traces have gaps. Compare with the deterministic hash: all or nothing per trace.

### Reflection

1. Which questions are answerable by a wide event store but not by metrics (give three with high-cardinality filters), and which are answered better by metrics?
2. Why must the sampling decision be a function of data present at every hop?
3. If you must keep 100% of one tenant's traffic for a contractual audit, how does that change the policy and the weights?
4. A request fan-out writes 15 log lines per request. At 10,000 req/s what is the byte volume compared with one canonical line, and what breaks first in the pipeline during an incident?

### Cleanup

`dep '{"error_rate":0}'`; keep `events.log` for the project's sampling analysis if you want it.

---

## Lab 10: Saturation, the capacity knee, and the low-traffic trap

### Goal

Find the throughput at which latency leaves the SLO, show that server-side service time hides the queue, check the discrete-event simulator against the real backend, and demonstrate why a ratio-based SLO alert misbehaves at 1 request per minute.

### Setup

```sh
lsof -tiTCP:9101 -sTCP:LISTEN | xargs kill 2>/dev/null; sleep 1
sdm backend --port 9101 --name knee > $W/knee.log 2>&1 &
dep '{"latency_ms":{"dist":"const","mean":50},"max_concurrent":8,"queue_len":64}'
```

Capacity in theory: 8 concurrent x 1/0.05 s = **160 requests per second**.

### Tasks

1. Predict the knee and the failure mode past it (queue depth 64 gives a maximum added wait of `64/160 = 0.4 s`; beyond that, 503s).
2. Ramp the offered load from 40 to 240 rps over 40 s and print per-interval latency: `sdm load http --url http://127.0.0.1:9101/ --rps-profile "0s:40,40s:240" --duration 40s --interval 5s --timeout 2s`. Note the interval at which p50 leaves the baseline, and when 503s start (`GET /__admin/stats`).
3. Compare the **client-side** percentiles with the backend's own reported `p50_ms/p99_ms` (service time only) from `/__admin/stats`. Which one tells you users are suffering?
4. Run the simulator for the same system (8 servers, 20 jobs/s each, constant service time) at four utilizations and compare with the ramp: `for l in 80 120 144 152; do sdm sim queue --arrival-rate $l --service-rate 20 --servers 8 --service-dist const --duration 2000s --seed 42 | sed -n '1p;4p;6,7p'; done`.
5. Write the **saturation alert**: which signals from this service would you export (in-flight, queue wait, rejected requests) and what would the rule be? Write the PromQL for "queue wait p99 > 100 ms for 2 minutes" given a histogram `queue_wait_seconds`. (The backend exports no `/metrics`: write the rule as text and unit-test it with `promtool` using synthetic series.)
6. **The low-traffic trap.** Use the lab 4 rules and the third test there (one failed request among 1 request per minute pages). Compute the page rate at 1 req/min and an organic failure rate of 0.05%: expected failures per day = `1,440 x 0.0005 = 0.72`, so **about 0.7 pages a day** from noise alone. Propose and test one mitigation: either require at least N requests in the long window (`and sum(increase(...[1h])) > 100`) or add synthetic traffic.

### What to measure

The ramp's knee (rps), p50 and p99 per interval, 503 count; the simulator's mean wait and p99 sojourn at four utilizations.

### Expected observations

* The knee is at about **160 rps** (elapsed time about 24 s of the ramp, where offered load crosses 160). Before it: p50 about 55-65 ms (50 ms service plus 5-15 ms of overhead; hardware-dependent). After it: p50 about **0.45-0.5 s** (50 ms plus a full queue of 64 at 160/s = 0.4 s) and the p99 about 0.5-0.55 s; **503s begin** (about 800-900 of 5,600 requests in this ramp). The change is abrupt, not gradual: a bounded queue converts overload into a plateau of high latency plus errors.
* `p99_ms` from `/__admin/stats` stays about **60 ms** the whole time: it measures service time only. A dashboard fed only by it says "healthy" while users see 0.5 s and 503s (README 3.5, 11: measure from the caller, and watch queue wait).
* Simulator (M/D/8, seed 42, 2,000 s, 200 s warmup excluded; your numbers should match these exactly if the version is unchanged):

  | Arrival rate | Utilization | Mean wait | p99 sojourn |
  |---|---|---|---|
  | 80/s | 0.50 | 0.42 ms | 63.7 ms |
  | 120/s | 0.75 | 4.6 ms | 92.3 ms |
  | 144/s | 0.90 | 22.4 ms | 184.7 ms |
  | 152/s | 0.95 | 51.8 ms | 313.4 ms |

  Mean sojourn (wait plus the 50 ms service) is 50.4, 54.6, 72.4 and 101.8 ms, i.e. 1.01x, 1.09x, 1.45x and 2.04x the service time. Mean wait grows about 5x from 75% to 90% utilization and 2.3x from 90% to 95%: the hockey stick. The simulator has no bounded queue and no fixed overhead, so past utilization 1 it diverges where the real backend plateaus and sheds; below the knee, add your measured 5-15 ms of overhead to the simulated sojourn and compare the *shape*.
* The low-traffic test fires on a single failed request (lab 4 task 6) and the mitigation silences it while still paging on a real outage (verify with a 2% outage at 1 req/s over several hours in the same test).

### Break it

Set `max_concurrent` to 0 (unlimited) and `cpu_ms` to 5: `dep '{"max_concurrent":0,"cpu_ms":5,"latency_ms":{"dist":"const","mean":0}}'`. Repeat the ramp. There is no queue limit any more, so the failure moves from "bounded queue full, 503s" to CPU saturation of your machine. Predict first, then observe and record: does latency still show an abrupt knee? do 503s appear? where does the knee land relative to your core count (`5 ms of CPU x rps` against the number of cores)? Which of the two failure modes would an autoscaler on CPU catch, and which would it miss?

### Reflection

1. Why is queue wait time a better saturation SLI than utilization?
2. At what utilization would you alert, given your simulator table and a p99 SLO of 150 ms?
3. If the backend's service time had a lognormal tail rather than a constant, would the knee move left or right? Test with `--service-dist lognormal:0.5`.
4. The knee you measured is for one instance on one machine. How do you turn it into a per-instance capacity figure with N+1 headroom for the capacity plan in the project?

### Cleanup

`lsof -tiTCP:9101 -sTCP:LISTEN | xargs kill`; `sdm backend --port 9101 --name dep &` for any later lab.

---

## Tool requests

Features that would make these labs cleaner. Not implemented, not used above; do not rely on them.

* `sdm backend --metrics`: a Prometheus-format `/metrics` endpoint (requests, in-flight, queue depth, rejected, service-time histogram) so lab 10 and the game day need no extra instrumented tier.
* `sdm backend` OpenTelemetry output (`--otlp URL`) that continues an incoming `traceparent`, so dependency spans appear in lab 6 and 8 traces.
* `sdm load http --header-gen "traceparent: otel"`: a fresh valid `traceparent` per request, and a way to print the trace id of the slowest request, to link the load generator to traces.
* `sdm load http --report prom`: write the generator's own results as a Prometheus textfile or push them, to compare "ground truth" and server-side series on one Grafana dashboard.
* IMPLEMENTED: `sdm backend --fault-schedule "at=2m,len=8m,error_rate=0.02"`: scripted fault timelines so labs 5 and 8 and the game day need no helper scripts.
* IMPLEMENTED: `sdm util burn --slo 99.9 --window 30d --error-ratio 0.02`: the burn-rate and time-to-exhaustion calculator from README 8.2 as a CLI, plus a `--simulate` mode that replays an outage against a rule set.
* `sdm gen logs`: structured log lines with controllable PII leakage (emails, tokens) for the redaction exercise in lab 9, and a seeded stream for the sampling analysis.
* `sdm util tail-lat` support for histogram exposition diffs, to check bucket-boundary error offline.
