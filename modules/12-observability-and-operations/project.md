# Module 12 project: Instrument and operate a system (SLOs, burn-rate alerts, dashboards as code, runbooks, a game day)

Time: 4-6 sessions of 2-3 hours, after labs 1-8. You will take a small order service, make it observable, define what "working" means for its users, wire alerts that page for the right reasons, build dashboards from code, write the runbooks, and then **operate it through a game day you did not script for yourself**: find the injected failures from telemetry alone, mitigate, and write the blameless postmortem. The deliverable is a repository plus a design document (`templates/design-doc.md`).

## 1. Scenario

You are the on-call owner of **Orderly**, the order service of a small online store. Product has just agreed that the service is "production" and wants three things before launch: a written reliability target the business accepts, alerts that wake a human only when users are hurting, and evidence (a game day) that the team can find and fix a failure at night. Traffic is 100 req/s on average with a 3x daily peak. The service depends on an **inventory** service and a **payments** service you do not own; either may be slow or fail.

Orderly itself is a stateless HTTP service. Everything it needs to remember is in its two dependencies, which are simulated with `sdm backend` so you can break them on demand.

## 2. The system under operation (SUO) contract

Build the service **in any language**. It must expose this observable behavior (the acceptance tests only use HTTP, files and `sdm`).

| Endpoint | Behavior |
|---|---|
| `GET /items/{id}` | 200 for ids 1-1000, 404 otherwise. Reads inventory (`GET http://127.0.0.1:9101/`) on a cache miss; caches 60 s per id in process. |
| `POST /orders` | Header `X-Sku` selects a sku. Calls inventory (`GET :9101/`) then payments (`GET :9102/`). Returns 201 if both are 2xx; 502 if either returns 5xx; 504 if either takes over 1 s (a timeout of 1 s per call). |
| `GET /health` | 200 if the process is up (liveness only, no dependency calls). |
| `GET /metrics` | Prometheus text format (version 0.0.4). |
| `POST /__admin/fault` | JSON `{"route":"/orders","extra_ms":240,"fraction":0.4}`: adds `extra_ms` of latency to that fraction of requests on that route; `{}` clears it. This is the knob the game-day facilitator uses to simulate a bad deploy. |

Run it on port 8001 (stable) and optionally a second instance on 8002 (`track=canary`). The dependencies: `sdm backend --port 9101 --name inventory` and `sdm backend --port 9102 --name payments`.

You may start from `modules/12-observability-and-operations/support/shop.py` as a *reference* for the metric shapes, but then requirements R1-R9 earn no credit on the rubric ("instrumentation" is capped at Meets). Writing the instrumentation yourself is part of the exercise.

## 3. Requirements

Each requirement is testable; the acceptance tests in section 6 cite them.

### Instrumentation

| ID | Requirement |
|---|---|
| R1 | `/metrics` is valid Prometheus text format: `promtool check metrics` reports nothing (HELP and TYPE present, base units, counters end in `_total`). |
| R2 | RED metrics per route *template*: `http_requests_total{route,code}` with `code` in `{2xx,4xx,5xx}`, and `http_request_duration_seconds{route}` as a **histogram** with a bucket boundary exactly at each latency SLO threshold (0.1 s for `/items`, 0.3 s for `/orders`) and a top finite bucket above the 1 s timeout. |
| R3 | Dependency metrics: `dependency_requests_total{dep,outcome}` (`ok`, `error`, `timeout`) and `dependency_request_duration_seconds{dep}`, so a slow dependency is visible from Orderly's own side. |
| R4 | Saturation: `http_in_flight_requests` gauge; and one metric for the wait before work starts if the language has a worker pool or accept queue (otherwise state why not). |
| R5 | All label values come from a bounded set known at design time. Every series is pre-registered at startup. Active series per instance <= **300** (measure: `count({job="shop",instance="..."})`). |
| R6 | One structured JSON **canonical log line** per request on stdout/stderr with at least `ts`, `level`, `msg`, `service`, `version`, `trace_id`, `route`, `status`, `duration_ms`, and a boolean for each cache or dependency decision that mattered. No request bodies, no `Authorization` header, no emails. |
| R7 | W3C `traceparent` propagation: accept an inbound header (start a new trace if absent or malformed), forward a header with the same trace id and your span id on every outbound call, return the trace id in an `X-Trace-Id` response header, and export spans to Jaeger over OTLP/HTTP (`http://127.0.0.1:4318/v1/traces`). Span names are templates, not raw paths. |
| R8 | `build_info{version,service} 1` gauge; the **version** also appears in every log line. |
| R9 | Telemetry overhead: p99 latency with all telemetry on is at most **10% above** (and p50 at most 1 ms above) the same service with metrics, logs and traces off (a start-time flag), at 300 req/s. |

### SLOs and alerts

| ID | Requirement |
|---|---|
| R10 | A written SLI/SLO table (in the design doc) for **availability** (`good` = not 5xx; `valid` = all requests, 4xx included as good) and **latency** (`/items` < 100 ms 99% of the time; `/orders` < 300 ms 99%), each with window, SLO, error budget in minutes **and** in requests at the average load, and the data source. |
| R11 | Burn-rate alerts for both SLIs (availability at SLO 99.9%; `/orders` latency, 99% under 0.3 s; `/items` latency at ticket severity only) with the multi-window structure of README 8.2 (1 h/5 m at 14.4 page, 6 h/30 m at 6 page, 3 d/6 h at 1 ticket), `severity`, `summary`, and a `runbook_url` that is a file in your repo. |
| R12 | The rules are **generated** from one template and one SLO definition file by a script you write (any language), with a window **scale factor** (1 for production, 1/12 for lab-scale game days). A change to an SLO target is a one-line change that regenerates rules, tests and the dashboard threshold lines. |
| R13 | `promtool check rules` passes and `promtool test rules` has **at least five** passing tests: fast burn fires at the predicted minute, slow burn fires and fast does not, a blip does not page, an outage that ends stops paging within 6 minutes, and the single-failed-request-at-low-traffic case behaves as you decided (page suppressed with a minimum-traffic guard, justified in the doc). |
| R14 | Cause-based alerts only where they cover a gap the burn alerts cannot: **target down** (`up == 0` for 1 m; with no responses there is no error ratio to burn), **no traffic** (`sum(rate(http_requests_total[10m])) == 0`, meaningful because the probe of section 4 always sends traffic), and a **Watchdog** alert that always fires. Each is routed to *ticket* or *page* with a stated reason. |
| R15 | Alertmanager config: group by `alertname`, a route per severity, and an inhibition rule (target down inhibits burn alerts on the same job). Show the routing tree with `amtool config routes show` or screenshots of the UI. |

### Dashboards and runbooks

| ID | Requirement |
|---|---|
| R16 | Dashboards are **generated files in git**, provisioned at startup; destroying the Grafana volume and restarting restores them with no manual step. |
| R17 | The overview dashboard passes the 60-second comprehension test (README 10) for three injected faults (dependency slow, dependency errors, bad deploy), done by someone other than the author, or by you against faults you did not choose. At most 20 panels; each panel has a question written in its description. |
| R18 | One runbook per alert, in `runbooks/<AlertName>.md`: what it means in user terms, first 5 minutes with exact commands and the expected result, mitigation options in order of preference, how to verify recovery, escalation, links. |
| R19 | A `Watchdog`-style self-check: the monitoring path (Prometheus to Alertmanager) is verified by a script that fails if the Watchdog alert is not present in `GET :9093/api/v2/alerts`. |

### Operations

| ID | Requirement |
|---|---|
| R20 | A **game day** (section 7) with three injected failures, run with named roles (IC, operator, scribe; you may play all three but write down who is speaking) and a timeline in UTC. |
| R21 | A blameless postmortem for the worst of the three, using the template of README 14.2, with action items classified detect/mitigate/prevent, each with an owner, due date and a measurable done criterion. |
| R22 | A cost and cardinality review: series per instance, scrape bytes, log bytes per request and per day at 10,000 req/s, spans kept per day under your sampling policy, and what you would drop first if the telemetry budget were halved. |

## 4. Load profile

Everything is generated with `sdm` (explicit seeds); a **traffic trace** makes runs repeatable.

```sh
# Item ids with a skewed popularity (zipf-like) so the in-process cache has something to do; seed fixed.
sdm gen keys --count 200000 --keyspace 1000 --dist zipf:1.1 --read-ratio 1.0 --seed 1201 --out $W/keys.csv
awk -F, 'NR>1 {split($3, a, ":"); print "/items/" (a[2] % 1000) + 1}' $W/keys.csv > $W/items.txt

# Orders stream (POST) with a daily-peak shape compressed into 20 minutes: 50 -> 300 -> 50 req/s total.
sdm load http --url http://127.0.0.1:8001/orders --method POST --header "X-Sku: sku-7" \
  --rps-profile "0s:20,300s:60,600s:60,900s:20,1200s:20" --duration 20m --warmup 10s --report text
sdm load http --url http://127.0.0.1:8001/ --path-file $W/items.txt \
  --rps-profile "0s:80,300s:240,600s:240,900s:80,1200s:80" --duration 20m --warmup 10s --report text
```

(The `sdm gen trace --kind catalog` paths (`/products/N`, `/search`) do not match the Orderly routes, so the two `--path-file`/POST streams above are the profile; if you want trace replay, write a one-line filter that maps catalog paths to `/items/{id}`.) Probe traffic: a steady 1 req/s synthetic `POST /orders` with `X-Sku: probe` from `sdm load http --rps 1 --duration 12h` (or in a loop) so a **no-traffic** alert is meaningful at night; document why it must not count toward business SLOs or must be excluded from them, whichever you choose.

| Scenario | Rate | Purpose |
|---|---|---|
| Baseline | 100 req/s (80 items, 20 orders) | steady state, SLO measurement |
| Daily peak | 300 req/s for 10 min | saturation and headroom |
| Overload | 2x peak (600 req/s) for 2 min | find the knee; check shedding and alerts |
| Probe | 1 req/s | low-traffic and no-traffic alerting |

## 5. SLOs and telemetry budgets

| Item | Target | Budget |
|---|---|---|
| Availability, all routes | 99.9% of requests not 5xx, 30-day rolling | 43.2 min of full outage, or 259,200 failed requests at 100 req/s average |
| `GET /items` latency | 99% under 100 ms | 1% of requests: `0.8 x 100 req/s x 2,592,000 s x 1%` = 2,073,600 slow items per 30 days |
| `POST /orders` latency | 99% under 300 ms | 1% of requests: `0.2 x 100 x 2,592,000 x 1%` = 518,400 slow orders per 30 days |
| Scrape health | `up` ratio >= 99.5% over 7 d | ticket below |
| Active series per instance | <= 300 | CI-style check |
| Telemetry overhead (R9) | p99 +10% at most | measured at 300 req/s |
| Page budget | <= 2 pages per 12 h shift in steady state | track in game-day report |

Show the arithmetic for every budget row in the design doc (the table above is the answer key for the two latency rows: `0.8 x 100 = 80 items/s`, `80 x 2,592,000 = 207,360,000` requests, `1% = 2,073,600`; `0.2 x 100 = 20 orders/s`, `20 x 2,592,000 = 51,840,000`, `1% = 518,400`).

## 6. Milestones

| # | Milestone | Done when |
|---|---|---|
| M1 | SUO and instrumentation (R1-R9) | A1-A5 pass; `design.md` sections 4 (API) and 5 (data: here the **telemetry data model**: metric names, labels, cardinality math) written |
| M2 | SLIs, SLOs, generated rules and tests (R10-R15) | A6-A9 pass; rule generator committed; `promtool test rules` shows >= 5 tests |
| M3 | Dashboards as code and runbooks (R16-R19) | A10-A12 pass; one runbook per alert; 60-second test recorded for 3 faults |
| M4 | Game day and postmortem (R20-R21) | A13 passes; timeline, mitigations and the postmortem in `gamedays/`; every action item has an owner and date |
| M5 | Capacity, cost, design doc (R22) | A14 passes; `design.md` complete (all 11 sections); knee, headroom and N+1 numbers measured, not guessed |

## 7. Acceptance tests

Put these in `tests/acceptance.sh` and run them against the stack. `W`, `M12`, `q` and `pt` are the lab helpers. Expected output is given in the comment.

```sh
# A1  (R1) exposition is valid
curl -s 127.0.0.1:8001/metrics | pt check metrics                 # prints nothing, exit 0

# A2  (R2, R3) counts reconcile with the generator exactly; latency within 5 ms on p50 and within 15% on p99
tot() { curl -s 127.0.0.1:8001/metrics | awk '/^http_requests_total/ {s += $NF} END {print s}'; }
a=$(tot); sdm load http --url http://127.0.0.1:8001/items/7 --rps 200 --duration 60s --report json > $W/a2.json; b=$(tot)
test "$((b - a))" -eq "$(jq .sent $W/a2.json)" && echo A2a ok   # exact
jq '.latency_ms | {p50, p99}' $W/a2.json                         # compare with: q 'histogram_quantile(0.99, sum by (le)(increase(http_request_duration_seconds_bucket{route="/items/:id"}[60s])))'

# A3  (R5) cardinality budget and pre-registration
q 'count({job="shop",instance=~".*:8001"})'                       # <= 300
curl -s 127.0.0.1:8001/metrics | grep -c '^http_requests_total'   # all route x class series present before any traffic (restart the service and check)

# A4  (R6, R7, R8) logs and traces
sdm load http --url http://127.0.0.1:8001/orders --method POST --rps 20 --duration 10s --report text >/dev/null
tail -n 200 $W/orders.log | jq -e 'select(.msg=="request") | has("ts","level","trace_id","route","status","duration_ms","version")' | sort -u    # true only
grep -E -c '@|Bearer |[0-9]{13,16}' $W/orders.log                 # 0
T=$(curl -si -XPOST http://127.0.0.1:8001/orders -H 'X-Sku: sku-1' | awk 'tolower($1)=="x-trace-id:" {print $2}' | tr -d '\r'); sleep 3
curl -s http://127.0.0.1:16686/api/traces/$T | jq '.data[0].spans | length'   # >= 3 spans in one trace: your server span plus the inventory and payments client spans
curl -s -o /dev/null -w '%{http_code}\n' -H 'traceparent: garbage' -XPOST http://127.0.0.1:8001/orders   # 201, not 400

# A5  (R9) overhead: run with telemetry on, then with it off (your start-time flag)
sdm load http --url http://127.0.0.1:8001/items/7 --rps 300 --duration 60s --warmup 5s --report json | jq '.latency_ms | {p50,p99}'

# A6  (R10-R12) rules generated and linted
./gen_rules --slo slo.yaml --scale 1 --out rules/ && pt check rules rules/*.rules.yml     # SUCCESS
./gen_rules --slo slo.yaml --scale 0.0833333 --out rules-lab/                              # lab-scale copy

# A7  (R13) alert tests
pt test rules tests/*.test.yml                                                             # SUCCESS, at least 5 test cases

# A8  (R14, R15, R19) routing and the monitoring-the-monitor check
curl -s 127.0.0.1:9093/api/v2/alerts | jq -e '[.[] | select(.labels.alertname=="Watchdog")] | length == 1'   # true
docker run --rm -v $W/alertmanager.yml:/a.yml --entrypoint amtool prom/alertmanager:v0.27.0 config routes show --config.file=/a.yml

# A9  (R11, R18) every alert links to a runbook that exists
grep -h runbook_url rules/*.rules.yml | sed -E 's/.*"(.*)".*/\1/' | while read u; do test -f "runbooks/$(basename "$u").md" || echo "MISSING $u"; done   # no output

# A10 (R16) dashboards survive destruction
docker compose $STACK down -v && docker compose $STACK up -d && sleep 20
curl -s -u admin:admin 'http://127.0.0.1:3000/api/search?query=' | jq '[.[] | select(.type=="dash-db")] | length'     # >= 1

# A11 (R17) panel budget
jq '.panels | length' dashboards/*.json                                                    # <= 20; every panel has a non-empty description:
jq -e '[.panels[] | select((.description // "") == "")] | length == 0' dashboards/*.json   # true

# A12 (R12) one-line SLO change regenerates everything
sed -i.bak 's/99.9/99.5/' slo.yaml && ./gen_rules --slo slo.yaml --scale 1 --out /tmp/r && diff -r rules /tmp/r | grep -c '^[<>]'   # non-zero: only threshold lines differ (page threshold 14.4 x 0.5% = 7.2%); then `pt check rules /tmp/r/*.rules.yml`; restore slo.yaml.bak
```

**A13, the game day (R20, R21).** A facilitator (a friend, or you running `gameday.sh` that picks the order randomly and seals it) injects three failures, 15 minutes apart, while `sdm load` runs the baseline profile and Prometheus uses the lab-scale rules (`--scale 0.0833333`, scrape 5 s). The injections use only the admin APIs in the contract:

| # | Injection | Command | What a good response shows |
|---|---|---|---|
| F1 | Payments slow 10x | `curl -XPOST 127.0.0.1:9102/__admin/config -d '{"latency_ms":{"dist":"const","mean":300}}'` | latency alert or SLO latency burn; dependency panel; `POST /orders` only |
| F2 | Bad deploy | `curl -XPOST 127.0.0.1:8002/__admin/fault -d '{"route":"/orders","extra_ms":240,"fraction":0.4}'` on the **canary** instance (give it 10% of traffic and a new `VERSION`) | latency regression in a **version/track** slice; trace span or log field that separates the slow requests |
| F3 | Flaky inventory | `sdm proxy --listen :9111 --upstream 127.0.0.1:9101 --admin :9112` in front of inventory, then `curl -XPOST 127.0.0.1:9112/faults -d '{"drop_rate":0.2}'` (point the service at `:9111`); if `sdm proxy` is not yet built, use `curl -XPOST 127.0.0.1:9101/__admin/config -d '{"error_rate":0.2}'` | availability burn alert page; dependency error outcome; retries if you implemented them |

The graded outputs are in `gamedays/`: UTC timeline, **time to detect** (injection to page), **time to mitigate**, which signal first showed each failure, which alerts did not fire and why, the runbook steps used, and the postmortem. Detection targets at lab scale: F3 (20% errors, burn 200) page within **90 seconds** (the 30 s short window plus evaluation), F1 and F2 detected by an alert or a documented dashboard check within **5 minutes**. Mitigation targets: roll back the fault or fail over within **3 minutes of detection**.

**A14 (capacity and cost, R22).** Produce, from measurements: the knee RPS of one instance (ramp with `--rps-profile` until the `/orders` p99 exceeds 300 ms), the headroom at the 300 req/s peak with N+1 instances, scrape bytes, log bytes per request (`wc -c` of the log divided by request count), and the trace volume per day at your sampling policy.

## 8. Stretch goals

1. **Canary analysis**: run stable and canary, and write a script that compares error ratio and p99 of the canary against the baseline over a 5-minute window with a tolerance and exits non-zero on regression; use it to gate the "deploy" in F2.
2. **Tail-based sampling** in a tiny collector you write (buffer spans by trace id for 30 s, keep all error and slow traces plus 1%); show the kept-bytes reduction and that no error trace is lost.
3. **Data-quality SLO**: persist orders in PostgreSQL (`docker compose -f infra/compose/postgres.yml up -d`) and add a freshness SLI (`now() - max(created_at)`) and a volume anomaly check against the same hour last week using `sdm gen metrics --anomaly` data; page on staleness with the same burn machinery or a ticket.
4. **Exemplars**: attach trace ids to histogram observations (OpenMetrics format, Prometheus `--enable-feature=exemplar-storage`) and build a Grafana panel that jumps from a latency bucket to a trace.
5. **Per-tenant SLO**: add a bounded `tier` label (free/pro/enterprise), alert per tier, and justify the cardinality.
6. **SLO report generator**: a script that outputs a monthly report (SLI, budget remaining, top 3 burn events with times) from the Prometheus API.

## 9. Deliverables

Repository layout (suggested):

```
m12-project/
  service/                 your code
  slo.yaml                 SLI/SLO definitions: the single source of truth
  gen_rules.*              rule and test generator (scale factor)
  rules/  rules-lab/       generated, committed
  tests/                   promtool tests + acceptance.sh
  dashboards/ gen_dash.*   generator and generated JSON
  runbooks/                one file per alert
  gamedays/                timeline, notes, postmortem
  design.md                the design document
```

`design.md` follows `templates/design-doc.md` section by section; module-specific content:

| Section | What to put there for this project |
|---|---|
| 1 Summary | What was built, the SLOs, the headline alerting decision, the game-day outcome in two numbers (TTD, TTM). |
| 2 Requirements | R1-R22 with your measured pass/fail; NFRs are the SLO table of section 5 with "how measured". Non-goals: multi-region, auth. |
| 3 Estimation | Telemetry volume: series, scrape bytes/s, log GB/day at 100 and 10,000 req/s, spans/day, Prometheus RAM and disk using the formulas of README 3.3 and 4.1; SLO budgets in minutes and requests. |
| 4 API | The SUO contract, the metrics page as an API (names, labels, units), the log schema, and the `traceparent` contract. |
| 5 Data model | The **telemetry data model**: metric catalog with cardinality per label, log fields, span names and attributes; retention per signal. |
| 6 Architecture | Telemetry flow diagram (service to Prometheus, Alertmanager, Grafana, Jaeger, logs), where each piece runs relative to the failure domain of what it monitors. |
| 7 Trade-offs | At least three real decisions with numbers: histogram bucket layout vs cardinality; burn-rate windows vs detection time/precision (cite your Lab 4/5 measurements); head vs tail sampling; page vs ticket for each alert; log sampling policy. |
| 8 Failure analysis | The table of section 8 of the template filled for the *observability stack and the service*: Prometheus down, Alertmanager down, scrape failure, cardinality blow-up, trace propagation break, clock skew; plus the three game-day failures with measured detection. Overload at 2x and 10x. Security and abuse: PII in telemetry, who can read dashboards. |
| 9 Capacity plan | Knee per instance, instance count for peak with N+1, Prometheus sizing, log and trace retention cost. Measured next to predicted. |
| 10 Rollout | How the alerts are rolled out (shadow/ticket-only for a week before paging), a deploy canary policy, and the error-budget policy the team would sign. |
| 11 Open questions | Honest list with owners. |
| Appendix | Every experiment: command, seed, raw numbers. The game-day timeline and the postmortem may live in `gamedays/` and be linked. |

## 10. Rubric

Score each criterion 0-3 (0 missing or wrong, 1 partial, 2 meets, 3 strong). 24 criteria points possible (8 x 3); 18 or more passes; 22 or more is excellent. Each criterion's levels:

| Criterion | 1 (partial) | 2 (meets) | 3 (strong) |
|---|---|---|---|
| Instrumentation correctness (R1-R5, R9) | Metrics exist but A2 or A3 fails; labels unbounded or not pre-registered | A1-A5 pass; histogram has SLO boundaries; reconciles exactly with `sdm load` | Also: overhead measured and under budget; found and fixed a real discrepancy and documented it; cardinality math in the doc matches the measurement |
| Logs and traces (R6-R8) | Logs unstructured or no trace id; traces fragmented | Canonical line with trace id; connected traces; malformed header handled | Also: sampling policy with reweighting; propagation test automated; orphan-span check; PII allow-list enforced by a test |
| SLO design (R10-R11) | SLO numbers but no budget arithmetic, or SLI includes client errors as bad | Both SLIs well-defined with budgets in minutes and requests; error-budget policy written | Also: SLO justified from user tolerance and dependency ceiling (serial availability math); low-traffic behavior designed |
| Alerts (R11-R15) | Static thresholds or only one window | Multi-window multi-burn for both SLIs; five+ promtool tests incl. blip and recovery; Watchdog; routing and inhibition | Also: rules generated from one source with scale factor; detection time, precision and reset time measured against the theory table; page-per-shift budget shown |
| Dashboards (R16-R17) | UI-built or more than 20 panels, or no thresholds | Generated, provisioned, survives volume deletion; 60-second test passed for 3 faults; panels documented | Also: drill-down links to traces and logs; deploy annotations; a measured time-to-diagnosis improvement versus a deliberately worse dashboard |
| Runbooks (R18) | Generic advice, no commands | One per alert with first-5-minutes commands, mitigation order, verification | Also: each runbook was *executed* in the game day and revised from what failed; automation script with dry-run for the most common action |
| Game day and postmortem (R20-R21) | Failures injected by yourself with known order; timeline missing | Three failures, telemetry-only diagnosis, TTD/TTM recorded, postmortem with contributing factors and classified action items | Also: facilitator-chosen blind order; all three detected within target; postmortem with "where we got lucky", no blame language, action items measurable and scheduled |
| Design doc, capacity and cost (R22, section 9) | Sections missing or numbers without derivation or source | All 11 sections; capacity measured with a knee and N+1; cost review with series, bytes and spans | Also: sensitivity analysis (which 3x error changes the design), explicit "what we would cut first", honest open questions with owners and resolution experiments |

Common deductions: any alert without a runbook (-1 on Alerts); a metric with an unbounded label (-1 on Instrumentation and a cap of 1); reconciliation not performed (cap of 1 on Instrumentation); postmortem that names a person as the cause (cap of 1 on Game day).
