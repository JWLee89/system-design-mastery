# Module 10 project: harden a deliberately fragile order system against a 12-scenario failure catalogue

Duration: 8-10 sessions of 2-3 hours (the lesson's day plan starts the project on day 5 and finishes it after day 8; budget the rest as extra sessions). Language: **any**. The system is specified by HTTP, SQL, message and metric contracts. You implement it in whatever language you like, or you use `sdm backend` stand-ins where the milestone table allows it. Nothing here requires a particular language or framework.

The deliverable is not a system that works on a sunny day. It is a system that is **proven** to behave to a stated SLO under 12 named failures, with each proof an automated test you can rerun, and each failure written up as a postmortem-style document.

---

## 1. Scenario

You inherit the order pipeline of a small online shop. It has five services, a Postgres database, a Redis cache and a message queue. It was built for the happy path: it works at 10% load with everything healthy and falls over in interesting ways otherwise. You are asked to (1) prove that it is fragile, with evidence, (2) harden it, and (3) leave behind the tests, runbooks and write-ups that let the next person keep it hardened.

### 1.1 Architecture in compose terms

Infrastructure comes from the shared stacks (start only the services you need):

```sh
docker compose -f infra/compose/postgres.yml up -d                  # Postgres 16 on :5432, user/password/db: app/app/app
docker compose -f infra/compose/redis.yml up -d redis               # Redis 7 on :6379 (single node; maxmemory 256mb, allkeys-lru)
docker compose -f infra/compose/kafka.yml up -d redpanda            # Redpanda (Kafka API) on :9092
```

The five services (ports are fixed so the chaos scripts can refer to them):

| Service | Port | Responsibility | Implement or stub |
|---|---|---|---|
| `gateway` | 8000 | public HTTP edge: routing, auth-free, rate and concurrency limits, request ids, deadlines | **implement** |
| `orders` | 8001 | order state machine, idempotency, outbox relay | **implement** |
| `inventory` | 8002 | product reads (Redis look-aside over Postgres) and stock reservations | **implement** |
| `payments` | 8003 | third-party payment provider (the fragile vendor you do not control) | **always** `sdm backend --port 8003 --name payments` (`GET /work?ms=30` stands for "charge") |
| `notifier` | 8004 | consumes `order-events`, writes `notifications`, exposes only `/health` and `/metrics` | **implement** |

A compose file skeleton for your own services (images are yours; Linux containers reach the host stacks via `host.docker.internal`; CPU and memory limits make capacity predictable and failures reproducible). Save as `project/app.yml`:

```yaml
name: m10-orders
x-svc: &svc
  extra_hosts: ["host.docker.internal:host-gateway"]
  restart: "no"
  deploy: {resources: {limits: {cpus: "1.0", memory: 512m}}}
services:
  gateway:
    <<: *svc
    image: ${IMAGE_GATEWAY:?set IMAGE_GATEWAY}
    ports: ["8000:8000"]
    environment: {ORDERS_URL: "http://orders:8001", INVENTORY_URL: "http://inventory:8002"}
  orders:
    <<: *svc
    image: ${IMAGE_ORDERS:?set IMAGE_ORDERS}
    ports: ["8001:8001"]
    environment:
      DATABASE_URL: "postgres://app:app@host.docker.internal:5442/app"   # via sdm proxy (scenario S8); 5432 if you skip the proxy
      INVENTORY_URL: "http://inventory:8002"
      PAYMENTS_URL: "http://host.docker.internal:8003"
      BROKER: "host.docker.internal:9092"
  inventory:
    <<: *svc
    image: ${IMAGE_INVENTORY:?set IMAGE_INVENTORY}
    ports: ["8002:8002"]
    environment:
      DATABASE_URL: "postgres://app:app@host.docker.internal:5432/app"
      REDIS_URL: "redis://host.docker.internal:6389"                      # via sdm proxy; 6379 if you skip the proxy
  notifier:
    <<: *svc
    image: ${IMAGE_NOTIFIER:?set IMAGE_NOTIFIER}
    ports: ["8004:8004"]
    environment: {DATABASE_URL: "postgres://app:app@host.docker.internal:5432/app", BROKER: "host.docker.internal:9092"}
```

Running the services as host processes instead is fine; then replace `host.docker.internal` with `localhost`. Whichever you choose, provide **one control script**, `project/ctl.sh`, that every chaos test calls: `ctl.sh start|stop|restart|pause|unpause|kill9 SERVICE` and `ctl.sh logs SERVICE`. The tests never know how a service is run.

Fault-injection proxies (from the shared toolbox) sit on the two data paths you will want to degrade:

```sh
sdm backend --port 8003 --name payments &
sdm proxy --listen :5442 --upstream localhost:5432 --admin :9192 &     # orders -> Postgres
sdm proxy --listen :6389 --upstream localhost:6379 --admin :9193 &     # inventory -> Redis
```

### 1.2 Contracts

**HTTP (public, on the gateway).**

| Request | Success | Failure modes you must return |
|---|---|---|
| `GET /api/catalog/{id}` (id is a product id 1..100000) | 200 `{"id","sku","title","price_cents","stock"}`; header `X-Degraded: stale` if served from stale cache | 404 unknown id; 503 with `Retry-After` when shedding or dependency is down and no cached copy exists |
| `POST /api/orders` body `{"user_id": 7, "product_id": 1, "qty": 1}`, optional header `Idempotency-Key` | 201 `{"order_id":"<uuid>","status":"paid"}`; a replay of the same key and body returns 200 with the identical body | 400 invalid body; 409 `{"error":"in_progress"}` for a concurrent duplicate key; 422 same key different body; 402 out of stock or declined (stored as the key's outcome); 503 (with `Retry-After`) or 504 for dependency failure or shedding; never 500 for an expected fault |
| `GET /api/orders/{id}` | 200 `{"order_id","status"}` with status in `pending, paid, failed` | 404 |
| `GET /health` (liveness) | 200 if the process is up | |
| `GET /ready` (readiness) | 200 only if the service can do useful work (its *hard* dependencies are reachable), 503 otherwise; a dependency being down must **not** take the whole fleet out of rotation (see R15) | |
| `GET /metrics` | Prometheus text format with the metrics in R23 | |

Every service also accepts `X-Request-Id` (generated at the gateway if absent) and `X-Deadline-Ms` (remaining budget, relative; see R5).

`POST /api/orders` without an `Idempotency-Key` creates a new order each time and is **not** retried by any intermediary. With a key, it is safe to retry.

**Order flow.** `orders` (1) inserts the order as `pending` (unique on `idempotency_key` when present); (2) asks `inventory` to reserve stock (`POST /reservations` body `{"order_ref","product_id","qty"}`, idempotent on `order_ref`); (3) charges `payments` (`GET /work?ms=30` stands for a charge; header `X-Idempotency-Key: <order id>`); (4) in **one** transaction sets the order `paid` and inserts an `outbox` row; (5) a relay publishes outbox rows to topic `order-events` and marks them published. If the charge fails definitively, release the reservation and mark the order `failed`.

**Events.** Topic `order-events`, key = order id, value JSON `{"order_id","user_id","product_id","qty","amount_cents"}`. The notifier writes one row to `notifications` per paid order. Poison messages go to `order-events.dlq`.

**Data (Postgres).** Create the schema once (it is valid PostgreSQL 16):

```sql
CREATE TABLE products (
  id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category text NOT NULL,
  price_cents bigint NOT NULL, currency char(3) NOT NULL, stock bigint NOT NULL CHECK (stock >= 0),
  created_at timestamptz NOT NULL
);
CREATE TABLE stock_baseline (id bigint PRIMARY KEY, stock bigint NOT NULL);   -- copy of initial stock, for the conservation invariant
CREATE TABLE orders (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id bigint NOT NULL, product_id bigint NOT NULL REFERENCES products(id), qty int NOT NULL CHECK (qty > 0),
  status text NOT NULL CHECK (status IN ('pending','paid','failed')),
  amount_cents bigint, idempotency_key text UNIQUE, request_fingerprint bytea,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE reservations (
  order_ref uuid PRIMARY KEY, product_id bigint NOT NULL REFERENCES products(id), qty int NOT NULL,
  state text NOT NULL CHECK (state IN ('held','committed','released')), created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE charge_log (               -- every attempt to charge, written by orders
  order_id uuid NOT NULL, attempt int NOT NULL, outcome text NOT NULL CHECK (outcome IN ('ok','declined','error','unknown')),
  at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (order_id, attempt)
);
CREATE TABLE outbox (
  id bigserial PRIMARY KEY, topic text NOT NULL, key text NOT NULL, payload jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), published_at timestamptz
);
CREATE INDEX outbox_unpublished ON outbox (id) WHERE published_at IS NULL;
CREATE TABLE notifications (order_id uuid PRIMARY KEY, sent_at timestamptz NOT NULL DEFAULT now());
```

(The `gen_random_uuid()` function is built in since PostgreSQL 13. `charge_log.outcome = 'unknown'` records a timeout, where the charge may or may not have happened.)

Seed data (quick path 100k products; the full path uses 1M with `--count 1m`):

```sh
mkdir -p /tmp/m10p
sdm gen products --count 100k --seed 1001 --format csv --no-header --out /tmp/m10p/products.csv
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1"
$PSQL < project/schema.sql                                   # the DDL above
$PSQL -c "\copy products FROM STDIN WITH (FORMAT csv)" < /tmp/m10p/products.csv
$PSQL -c "UPDATE products SET stock = 1000000000 WHERE id <= 100;" -c "INSERT INTO stock_baseline SELECT id, stock FROM products;" -c "ANALYZE;"
```

### 1.3 The failure catalogue

| ID | Scenario | Injection (inject / restore) |
|---|---|---|
| S1 | Payments is slow (3 s per call) | `curl -X POST localhost:8003/__admin/config -d '{"latency_ms":{"dist":"const","mean":3000}}'` / back to mean 30 |
| S2 | Payments returns errors for 30% of calls | `... -d '{"error_rate":0.3}'` / `0` |
| S3 | Payments hangs (accepts, never answers) | `... -d '{"fail_mode":"hang"}'` / `"none"` |
| S4 | Inventory crashes for 90 s | `ctl.sh kill9 inventory` / `ctl.sh start inventory` |
| S5 | Redis is down for 120 s | `docker compose -f infra/compose/redis.yml stop redis` / `start redis` |
| S6 | Redis loses all data (cold cache) at full load | `docker compose -f infra/compose/redis.yml exec -T redis redis-cli FLUSHALL` |
| S7 | Postgres freezes for 30 s (not a clean stop: a hang) | `docker pause sdm-postgres` / `docker unpause sdm-postgres` |
| S8 | Gray network failure between orders and Postgres: 5% of connections drop mid-stream | `curl -X POST localhost:9192/faults -d '{"drop_rate":0.05}'` / `DELETE` |
| S9 | The message broker is down for 120 s | `docker compose -f infra/compose/kafka.yml stop redpanda` / `start redpanda` |
| S10 | Notifier is killed three times mid-batch, and a poison message arrives | `ctl.sh kill9 notifier` x3; poison produced with `rpk` |
| S11 | Traffic spike to 5x capacity, then back (metastable-failure test) | load profile, see 3.3 |
| S12 | Bad release reaches the canary, plus a schema change under load | route 5% of order traffic to a faulty `orders` replica; rename a column online |

### 1.4 The deliberately fragile baseline (milestone M0)

Your first implementation (or the one you are given) must exhibit each of these defects, so that there is something to measure and fix. Record the evidence (a load report, a metric, a SQL result) for each in your design doc appendix.

| # | Defect | How to demonstrate it |
|---|---|---|
| F1 | No timeouts on any outbound call (library defaults) | S3: the service stops answering within seconds |
| F2 | Every tier retries 3 times immediately on any error | S2: payments `served` is well above 1.0x the charge attempts requested |
| F3 | A single shared worker pool of 32 per service; unbounded accept queue | S1: `GET /api/catalog` becomes slow while payments is slow |
| F4 | Charges are not idempotent; a retry after a timeout can charge twice | S8: `charge_log` shows two `ok` rows for one order, or an order with `unknown` retried blindly |
| F5 | Cache TTL is a fixed 60 s with no jitter and no request coalescing | S6: database load spikes to the number of requests, not the number of keys |
| F6 | A Redis error is a 500 | S5: reads fail instead of falling back |
| F7 | Event publish happens after the DB commit, in process (dual write) | S9: paid orders without events |
| F8 | The notifier commits its offset before processing | S10: paid orders without notifications after a kill |
| F9 | `/ready` and `/health` always return 200 | any dependency failure: traffic keeps flowing to a useless instance |
| F10 | Unbounded DB connection pool | S5/S6: `pg_stat_activity` count explodes, Postgres refuses connections |
| F11 | Stock decrement is not idempotent | retried reservation decrements twice (stock conservation invariant fails) |
| F12 | Releases replace all instances at once; migrations are one-step renames | S12 |

---

## 2. Requirements

All requirements are testable; the test is in section 5. "Baseline p99" means the p99 you measure at milestone M1 at the steady-state load of section 3.1.

### 2.1 Timeouts and deadlines

* **R1.** Every outbound call (HTTP, SQL, Redis, broker) has a connect timeout and a per-attempt timeout, both configurable by environment variable and with no unbounded default. The per-attempt timeout for each dependency is chosen from the *measured* healthy latency (p99.9 or a stated multiple), and the choice is recorded in the design doc.
* **R2.** The gateway assigns each `POST /api/orders` a total deadline of 1,400 ms and each `GET /api/catalog` a deadline of 250 ms, and forwards the **remaining budget** (relative, not absolute) in `X-Deadline-Ms` on every hop.
* **R3.** A service that receives a request with remaining budget of 10 ms or less returns 504 without starting work (no dependency call, no DB write).
* **R4.** Under S3 (payments hang), at least 99% of `POST /api/orders` receive a response within 1,500 ms (a 503 or 504 counts as a response here, not as a "good" SLO event).

### 2.2 Retries and idempotency

* **R5.** Retries happen at **one** layer per dependency (state which in the design doc). Retried outcomes are limited to connect errors, timeouts and 503 from an idempotent call; 4xx and overload signals (breaker open, shed, 429) are never retried.
* **R6.** Retries use a budget: retries may not exceed 10% of first attempts to that dependency over a sliding 10 s window, and use full or decorrelated jitter with a 2 s cap.
* **R7.** Under S2 the total payment attempts (`charge_log` rows) divided by orders attempted is at most 1.15, and write success is at least 75%.
* **R8.** `POST /api/orders` with an `Idempotency-Key` is idempotent as specified in 1.2: replays return the stored response, a concurrent duplicate returns 409 in-progress, and a different body returns 422. The key and the order row are created in the same transaction.
* **R9.** After a charge attempt that ended in `unknown` (timeout), the next attempt for the same order carries the same `X-Idempotency-Key` header and is recorded in `charge_log`. No order ever has two `ok` charge rows.
* **R10.** Stock reservations are idempotent on `order_ref`; stock conservation holds: for every product, `stock_baseline.stock - products.stock` equals the sum of `qty` of reservations in state `held` or `committed`.
* **R11.** Reservations in state `held` for longer than 120 s are released by a reaper; no order stays `pending` longer than 180 s (it becomes `paid` or `failed`).

### 2.3 Isolation, overload and degradation

* **R12.** Each dependency of each service has its own concurrency limit (bulkhead); a slow `payments` must not reduce the capacity of any endpoint that does not call `payments`. Under S1, `GET /api/catalog` keeps its SLO.
* **R13.** Each dependency has a circuit breaker (failure ratio, minimum calls, open duration with jitter, bounded half-open probes) whose state is exported as a metric; an open breaker returns a non-retryable 503 in under 50 ms.
* **R14.** The gateway enforces a concurrency limit per request class (reads and writes are separate classes with separate limits). Over the limit it returns 503 with `Retry-After` in under 20 ms. Writes are protected from read overload (S11).
* **R15.** `/ready` reflects **hard** dependencies only (Postgres for `orders`, `inventory` and `notifier`; the broker for `notifier`). A Redis or payments outage must not flip `/ready` to 503 on any instance (a correlated readiness failure removes the whole fleet).
* **R16.** Catalog reads degrade in order: fresh cache, stale cache (up to 10 minutes past expiry, flagged `X-Degraded: stale`), Postgres (bounded by a limit of 20 concurrent DB reads), shed. Under S4 and S5 the read SLI stays at or above the thresholds in 5.1.
* **R17.** Cache entries use TTL 60 s plus random jitter of at least +/- 20%, and concurrent misses for the same key are coalesced into one backend call (single flight). Under S6 the number of Postgres calls for the product `SELECT` during the first 10 s is at most 1.2 times the number of *distinct* keys requested in that time.

### 2.4 Data safety

* **R18.** Order state change to `paid` and the `outbox` insert are in one transaction. The relay publishes with a stable message key and at-least-once semantics, marks rows published after the broker acknowledges, and keeps order per key. Under S9 no order is lost and none is notified twice.
* **R19.** The notifier is an idempotent consumer: it processes a message, then commits the offset after the DB write; `notifications.order_id` is the dedupe key. After any number of kills (S10), `notifications` has exactly one row per paid order.
* **R20.** A message that fails processing 5 times (backoff between attempts) is published to `order-events.dlq` with the error and the consumer moves on; the lag recovers to 0 within 30 s of the poison message.
* **R21.** An order acknowledged to a client with 201 or 200 is never lost: it exists in Postgres as `paid` after any scenario (the audit check of 5.2).
* **R22.** Releases and migrations are rollback-safe for one version: a column rename runs as expand, backfill, switch, contract with the application running throughout (S12), with zero failed requests attributable to the migration and `lock_timeout` set on every DDL.

### 2.5 Observability and operations

* **R23.** Every service exports at least: `http_requests_total{service,route,code}`, `http_request_duration_seconds` (histogram), `dependency_calls_total{service,dep,outcome}` where outcome is `ok|error|timeout|rejected|shed`, `dependency_retries_total{service,dep}`, `breaker_state{service,dep}` (0 closed, 1 half-open, 2 open), `inflight{service,class}`, `outbox_unpublished` (orders), `consumer_lag` (notifier) and `cache_hits_total`, `cache_misses_total` (inventory).
* **R24.** SLIs are computed from the edge (the load generator and the gateway metrics), not from per-service internals, as `good / valid` per section 4.
* **R25.** Alerts are defined (as files: a rules document) for multi-window burn rate: 14.4x over 1 h with a 5 min confirmation, and 6x over 6 h with a 30 min confirmation, for each SLO in section 4; each alert links to a runbook.
* **R26.** Each of the 12 scenarios has an automated chaos test (`chaos/sNN.sh`) that exits 0 on pass, 1 on a failed assertion, and always restores the system (even on failure or interrupt, using a trap). Each test has an abort guard: abort and restore if the edge error ratio exceeds 25% for 15 consecutive seconds beyond the scenario's own expectation.
* **R27.** Each scenario has a runbook (template `templates/runbook.md`) with exact detection signals and first-response commands, and a postmortem-style write-up (template `templates/postmortem.md`) of the *baseline's* failure under that scenario, with timeline, contributing factors (not a single root cause), and action items that map to the requirements above.
* **R28.** A regression run, `accept/run-all.sh`, executes all 12 tests in sequence (about 45 minutes), leaves the system clean, and prints a pass/fail table.
* **R29.** A hypothesis log (as in Lab 5) lists the prediction you made for each scenario before the first run against the hardened system, the observation and the verdict. At least three of your predictions should be refuted at some point; if none were, your predictions were too easy.
* **R30.** An error budget policy of at most one page states what happens when a budget is exhausted (for example: freeze features for the service, spend the sprint on the top postmortem action items) and who decides.

---

## 3. Load profile

Everything is generated by `sdm` so runs are reproducible. Create the inputs once:

```sh
mkdir -p /tmp/m10p
# Zipf-skewed catalogue keys: a hot set that a cache can hold, and a long tail it cannot.
sdm gen keys --keyspace 100000 --dist zipf:1.1 --read-ratio 1.0 --count 400k --seed 1004 --out /tmp/m10p/keys.csv
awk -F, '{k=$3; gsub(/[^0-9]/,"",k); print "/api/catalog/" (k % 100000) + 1}' /tmp/m10p/keys.csv > /tmp/m10p/paths.txt
echo '{"user_id": 7, "product_id": 1, "qty": 1}' > /tmp/m10p/order-body.json
sdm util wait-http http://localhost:8000/health --timeout 60s
```

(If your `sdm load http` takes `--url` as a complete URL and appends nothing, use `--url http://localhost:8000` with `--path-file`; check `sdm load http --help`. The `gen keys` key column may not be numeric in your build; the `awk` maps whatever it is onto ids 1 to 100000.)

### 3.1 Steady state (the baseline and the background for every scenario)

Reads at 300 rps and writes at 30 rps for the duration of the scenario. The request timeout equals the SLO latency, so "success" in the report means "2xx within the SLO latency".

```sh
sdm load http --url http://localhost:8000 --path-file /tmp/m10p/paths.txt \
    --rps 300 --duration 300s --warmup 10s --timeout 250ms --concurrency 512 \
    --interval 1s --report json --out /tmp/m10p/reads.jsonl > /tmp/m10p/reads.json &
sdm load http --url http://localhost:8000/api/orders --method POST --body-file /tmp/m10p/order-body.json \
    --header 'Content-Type: application/json' \
    --rps 30 --duration 300s --warmup 10s --timeout 1500ms --concurrency 128 \
    --interval 1s --report json --out /tmp/m10p/writes.jsonl > /tmp/m10p/writes.json &
wait
```

Writes in the load profile carry no `Idempotency-Key` (the generator cannot vary a header per request); each creates a distinct order on product 1, which has effectively unlimited stock. Correctness checks use the audit client of section 5.2, which sends unique keys.

### 3.2 Capacity measurement (milestone M1)

Find the read path's knee: `--rps-profile "0s:100,120s:2000"` against the read path, find the rate where p99 exceeds the SLO latency or errors start. Declare `C_read` as 80% of that rate and `C_write` likewise for writes (`--rps-profile "0s:10,120s:400"` with `--body-file`). The overload test (S11) is defined relative to these.

### 3.3 Overload spike (S11)

```sh
# 5x the declared read capacity for 60 s, preceded and followed by steady state. Set PEAK = 5 * C_read.
sdm load http --url http://localhost:8000 --path-file /tmp/m10p/paths.txt \
    --rps-profile "0s:300,30s:300,35s:$PEAK,95s:$PEAK,100s:300,220s:300" --duration 220s \
    --timeout 250ms --concurrency 4096 --interval 1s --report json --out /tmp/m10p/s11-reads.jsonl > /tmp/m10p/s11-reads.json
```

with the 30 rps write load running alongside.

### 3.4 Data volume

Quick path: 100k products, 100k-line path file, runs of 5 minutes per scenario. Full path: 1M products (`--count 1m`, ids to 1,000,000: change the modulo in the `awk` accordingly), `gen keys --count 4m`, runs of 10 minutes, and Postgres under a realistic working set (`shared_buffers=256MB` against a table of about 120 MB for 1M products; to make the cache matter, also load 20M `orders` rows as in Lab 7 and note the effect on S6 and S7).

---

## 4. SLOs

All SLIs are request-based and measured at the edge as `good / valid`. A request is **valid** unless the client sent it malformed or the offered load exceeded the declared capacity by more than the S11 spike allows. Windows are rolling 30 days; the scenarios are tested over 5-minute windows with the per-scenario thresholds of section 5.1.

| SLO | SLI (good / valid) | Target | Budget over 30 days (at the steady-state rate) |
|---|---|---|---|
| SLO-R: catalog reads | `GET /api/catalog/{id}` that returns 2xx within 250 ms / valid reads | 99.9% | 300 rps * 2,592,000 s = 777.6M reads; 0.1% = 777,600 bad |
| SLO-W: order writes | `POST /api/orders` that returns 200 or 201 within 1,500 ms / valid writes (402 for out of stock counts as good: the system did the right thing) | 99.5% | 30 rps => 77.76M writes; 0.5% = 388,800 bad |
| SLO-N: notification freshness | paid orders with a `notifications` row within 30 s / paid orders | 99% | measured by SQL on `orders.updated_at` vs `notifications.sent_at` |
| SLO-D: durability and integrity | acknowledged orders missing, duplicate charges, duplicate notifications | 0 (not a ratio: any occurrence is a postmortem) | none |

Burn-rate arithmetic you must use in the alert definitions (R25): for SLO-R the error ratio threshold at 14.4x is `14.4 * 0.001 = 1.44%` over 1 h, and at 6x is 0.6% over 6 h; for SLO-W they are 7.2% and 3.0%.

---

## 5. Acceptance tests

### 5.1 Per-scenario expected SLO behaviour

Each test runs the steady state of 3.1 for the stated window with the injection from 60 s to 180 s (S11 and S12 as specified), and asserts the following computed from the load reports and from SQL. "Baseline" means the figure measured at M1. Thresholds were chosen from the arithmetic in the lesson (Little's law for worker demand, 10% retry budget, breaker open times); they are not magic, and you may tighten them but not loosen them without a written justification.

| ID | During the injection | After restore |
|---|---|---|
| S1 | read SLI >= 99.9% and read p99 <= 1.5x baseline (isolation, R12); at least 95% of writes after the breaker opens are answered within 100 ms with 503 and `Retry-After`; breaker opens within 15 s | writes at >= 99% good within 30 s of restore; no `held` reservation older than 120 s after 3 min (R11) |
| S2 | write success >= 75% (R7); `charge_log` rows / orders attempted <= 1.15; read SLI >= 99.9% | write SLI back to >= 99.5% within 10 s; zero orders with two `ok` charges |
| S3 | >= 99% of writes answered within 1,500 ms (R4); read SLI >= 99.9%; `inflight{class=write}` never exceeds the write limit; `/health` and `/ready` of every service stay 200 | writes good >= 99% within 30 s |
| S4 | cached keys: read SLI >= 99.0% (stale served, `X-Degraded: stale` present); uncached keys: 503 with `Retry-After` in under 100 ms; writes 503 in under 500 ms (reservation impossible) | read SLI back >= 99.9% within 20 s; inventory request rate does not exceed 2x its baseline rate for more than 5 s (no recovery stampede) |
| S5 | read SLI >= 99.0%; read p99 <= 4x baseline; Postgres connections (`SELECT count(*) FROM pg_stat_activity WHERE datname='app'`) never exceed 40; shedding (503) is used beyond the DB read limit | hit ratio >= 90% within 60 s; read SLI >= 99.9% within 60 s |
| S6 | Postgres `products` SELECT calls in the first 10 s <= 1.2 x distinct keys requested (R17); peak Postgres connections <= 40; read SLI >= 99.5% | hit ratio >= 90% within 60 s; the TTLs of 1,000 sampled keys have a standard deviation of at least 5 s (jitter present) |
| S7 | writes answered within 1,500 ms with 503/504 (never hung); reads from cache keep SLI >= 99.0% for cached keys; no process restarts needed | writes good >= 99% within 30 s of unpause without restarting any service (pool recovers); audit check passes (R21) |
| S8 | write success >= 99% (safe retries absorb the drops); read SLI >= 99.9%; no duplicate order for any idempotency key (INV1) | nothing to do: the fault is removed, nothing degrades |
| S9 | write SLI >= 99.5% (the outbox absorbs the outage); `outbox_unpublished` grows; reads unaffected | `outbox_unpublished` returns to 0 within 60 s; every paid order has exactly one notification within 120 s; no duplicates |
| S10 | during the three kills the write SLI is unaffected (notifier is async); `notifications` count is unchanged by redeliveries | `notifications` has exactly one row per paid order (INV5); poison message in `order-events.dlq` after at most 5 attempts; `consumer_lag` 0 within 30 s |
| S11 | during the spike: goodput (2xx within 250 ms per second) >= 80% of `C_read`/0.8 (that is, of the measured knee); p99 of *accepted* requests <= 3x baseline; every shed response is 503 with `Retry-After` in under 20 ms; **write SLI >= 99%** throughout | after the spike ends: read SLI >= 99.9% within 30 s (no metastable state); `inflight` returns to baseline |
| S12 | canary: the faulty replica's error ratio is detected and its weight set to 0 within 60 s; total write error ratio over the 5-minute window <= 0.5%; migration: `pgbench`-style or load-generator write failures attributable to DDL = 0, and the longest write latency during any DDL step <= 3 x baseline p99 + `lock_timeout` | final state: one column name, no dual-write trigger, both app versions tested before contract |

### 5.2 Scripts

Shared library, `chaos/lib.sh` (POSIX-ish shell + `curl`, `jq`, `psql` via docker). Write it once; every scenario sources it:

```bash
#!/usr/bin/env bash
# chaos/lib.sh
set -u
GW=http://localhost:8000
PSQL="docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -At -v ON_ERROR_STOP=1"
OUT=${OUT:-/tmp/m10p/run-$(date +%s)}; mkdir -p "$OUT"
FAILS=0
RESTORE_CMDS=()                                   # each scenario pushes its restore command
restore_all() { for c in "${RESTORE_CMDS[@]}"; do eval "$c" >/dev/null 2>&1; done; }
trap 'restore_all; exit 130' INT TERM
trap 'restore_all' EXIT

start_load() {      # start_load NAME DURATION: steady state of 3.1, reports in $OUT/NAME-{reads,writes}.json(l)
  sdm load http --url $GW --path-file /tmp/m10p/paths.txt --rps 300 --duration "$2" --warmup 10s --timeout 250ms \
     --concurrency 512 --interval 1s --report json --out $OUT/$1-reads.jsonl > $OUT/$1-reads.json &
  sdm load http --url $GW/api/orders --method POST --body-file /tmp/m10p/order-body.json \
     --header 'Content-Type: application/json' --rps 30 --duration "$2" --warmup 10s --timeout 1500ms \
     --concurrency 128 --interval 1s --report json --out $OUT/$1-writes.jsonl > $OUT/$1-writes.json &
}
wait_load() { wait; }
sli()        { jq -r '(.ok_2xx / .sent)' "$1"; }                        # good / valid for a whole report
p99()        { jq -r '.latency_ms.p99' "$1"; }
ge()         { awk -v a="$1" -v b="$2" 'BEGIN{exit !(a>=b)}'; }          # ge A B  =>  A >= B
le()         { awk -v a="$1" -v b="$2" 'BEGIN{exit !(a<=b)}'; }
check()      { # check "description" cmd...   => prints PASS/FAIL, counts failures
  local d="$1"; shift
  if "$@"; then echo "PASS  $d"; else echo "FAIL  $d"; FAILS=$((FAILS+1)); fi
}
admin_payments() { curl -fsS -X POST localhost:8003/__admin/config -H 'Content-Type: application/json' -d "$1" >/dev/null; }
metric()     { curl -fsS "http://localhost:$1/metrics" | awk -v m="$2" '$1 ~ "^"m {s+=$NF} END{print s+0}'; }
finish()     { echo "failures: $FAILS"; [ "$FAILS" -eq 0 ]; }
```

(For the **windowed** checks of 5.1, for example "read SLI during the injection window only", compute from the `--out` JSON-lines: select the interval records between seconds 60 and 180 with `jq` and divide the sums of `ok_2xx` by `sent`; the record field names follow your build's `--out` format, check one line first. `sdm util tail-lat --window 1s < FILE` gives the per-second percentiles for p99 assertions.)

A complete example, `chaos/s01.sh` (payments slow):

```bash
#!/usr/bin/env bash
. "$(dirname "$0")/lib.sh"
RESTORE_CMDS+=("admin_payments '{\"latency_ms\":{\"dist\":\"const\",\"mean\":30},\"fail_mode\":\"none\"}'")

echo "S1: payments slow. Hypothesis: reads keep SLO; writes fail fast after the breaker opens; recovery < 30 s."
start_load s1 300s
sleep 60
admin_payments '{"latency_ms":{"dist":"const","mean":3000}}'
sleep 120
admin_payments '{"latency_ms":{"dist":"const","mean":30}}'
wait_load

# whole-run reads are a conservative bound: injection is 40% of the run
check "reads SLI >= 99.9% over the run"      ge "$(sli $OUT/s1-reads.json)" 0.999
check "reads p99 <= 1.5 x baseline"          le "$(p99 $OUT/s1-reads.json)" "$(awk -v b=${BASELINE_READ_P99:?} 'BEGIN{print b*1.5}')"
# breaker metric must have opened at least once on orders
check "orders breaker for payments opened"   test "$(metric 8001 breaker_state)" -ge 0   # replace with a transition counter in your implementation
# no leaked reservations 3 minutes after restore
sleep 180
check "no held reservation older than 120 s" test "$($PSQL -c "SELECT count(*) FROM reservations WHERE state='held' AND created_at < now() - interval '120 seconds'")" = 0
finish
```

The audit client (used by S7, S8, S9, S10 and by the final regression), `chaos/audit-writer.sh COUNT OUTFILE RUN_ID`, sends unique keys, retries with the **same** key, and records what the client was told:

```bash
#!/usr/bin/env bash
# audit-writer.sh COUNT OUTFILE RUN_ID : COUNT logical orders, 4 in parallel, up to 6 attempts each.
N=$1; OUT=$2; RUN=$3
one() {
  local key="$RUN-$1" i=0 resp code body id
  while [ $i -lt 6 ]; do
    resp=$(curl -s -m 3 -w '\n%{http_code}' -X POST http://localhost:8000/api/orders \
        -H 'Content-Type: application/json' -H "Idempotency-Key: $key" \
        -d '{"user_id": 7, "product_id": 1, "qty": 1}')
    code=$(printf '%s' "$resp" | tail -n1); body=$(printf '%s' "$resp" | sed '$d')
    case "$code" in
      200|201) id=$(printf '%s' "$body" | jq -r .order_id); echo "$key $code $id" >> "$OUT"; return ;;
      402|422|400) echo "$key $code -" >> "$OUT"; return ;;
    esac
    i=$((i+1)); sleep "0.$((RANDOM % 5 + 2))"
  done
  echo "$key gave-up -" >> "$OUT"
}
export -f one; export OUT RUN
: > "$OUT"
seq 1 "$N" | xargs -P 4 -I{} bash -c 'one {}'
```

Integrity invariants, `accept/invariants.sql` (each query must return **zero rows**; run it after every scenario):

```sql
-- INV1: at most one order per idempotency key
SELECT idempotency_key, count(*) FROM orders WHERE idempotency_key IS NOT NULL GROUP BY 1 HAVING count(*) > 1;
-- INV2: at most one successful charge per order
SELECT order_id, count(*) FROM charge_log WHERE outcome = 'ok' GROUP BY 1 HAVING count(*) > 1;
-- INV3: every paid order has exactly one successful charge
SELECT o.id FROM orders o WHERE o.status = 'paid' AND (SELECT count(*) FROM charge_log c WHERE c.order_id = o.id AND c.outcome = 'ok') <> 1;
-- INV4: every paid order has an outbox row
SELECT o.id FROM orders o WHERE o.status = 'paid' AND NOT EXISTS (SELECT 1 FROM outbox b WHERE b.key = o.id::text);
-- INV5: every paid order older than 120 s has a notification
SELECT o.id FROM orders o LEFT JOIN notifications n ON n.order_id = o.id
 WHERE o.status = 'paid' AND o.updated_at < now() - interval '120 seconds' AND n.order_id IS NULL;
-- INV6: stock conservation for the load product ids
SELECT b.id FROM stock_baseline b JOIN products p ON p.id = b.id
 LEFT JOIN (SELECT product_id, sum(qty) q FROM reservations WHERE state IN ('held','committed') GROUP BY 1) r ON r.product_id = b.id
 WHERE b.stock - p.stock <> coalesce(r.q, 0);
-- INV7: no stale pending orders or leaked reservations
SELECT id FROM orders WHERE status = 'pending' AND created_at < now() - interval '180 seconds';
SELECT order_ref FROM reservations WHERE state = 'held' AND created_at < now() - interval '120 seconds';
```

Audit check for R21 after a scenario:

```bash
awk '$2==200||$2==201 {print $3}' $OUT/audit.txt | sort -u > $OUT/acked.ids
$PSQL -c "SELECT id FROM orders WHERE status='paid'" | sort -u > $OUT/paid.ids
test -z "$(comm -23 $OUT/acked.ids $OUT/paid.ids)" && echo "PASS: every acknowledged order exists as paid"
awk '$2=="gave-up"' $OUT/audit.txt | wc -l        # logical orders the client gave up on: allowed, but report them
$PSQL -f accept/invariants.sql                     # all queries must print nothing
```

Per-scenario inject, assert summary (the tests of 5.1 as shell fragments; each uses `start_load`, `check`, `finish`):

| ID | Inject (at 60 s) / restore (at 180 s) | Extra assertions beyond the table in 5.1 |
|---|---|---|
| S1 | `admin_payments latency 3000` / back to 30 | the 100 ms fast-fail check: take the `--out` records of writes in the window and assert at least 95% have `latency <= 100 ms` after the first 15 s |
| S2 | `admin_payments '{"error_rate":0.3}'` / `0` | `$PSQL -c "SELECT count(*)::float / NULLIF((SELECT count(*) FROM orders WHERE created_at > now() - interval '5 minutes'),0) FROM charge_log WHERE at > now() - interval '5 minutes'"` <= 1.15; INV2 |
| S3 | `admin_payments '{"fail_mode":"hang"}'` / `"none"` | `curl -s -m 2 localhost:8001/health` and `/ready` return 200 every second of the window (loop with `curl -w '%{http_code}'`) |
| S4 | `ctl.sh kill9 inventory` / `ctl.sh start inventory` | `curl -sI $GW/api/catalog/1 \| grep -i x-degraded`; uncached key (`/api/catalog/99999` before warm-up): 503 with `Retry-After` |
| S5 | `docker compose -f infra/compose/redis.yml stop redis` / `start redis` | sample `pg_stat_activity` every second in the background and assert max <= 40 |
| S6 | at 60 s: `redis-cli FLUSHALL` (via `docker compose ... exec -T redis redis-cli FLUSHALL`); no restore needed | `SELECT calls FROM pg_stat_statements WHERE query ILIKE '%FROM products%' ...` delta over the first 10 s; `redis-cli --scan --count 1000 \| head -1000 \| xargs -n1 redis-cli ttl` standard deviation >= 5 |
| S7 | `docker pause sdm-postgres` / `docker unpause sdm-postgres` (30 s instead of 120 s) | run the audit client for 300 orders across the pause; the R21 audit; INV1-INV7 |
| S8 | `curl -X POST localhost:9192/faults -d '{"drop_rate":0.05}'` / `DELETE` | audit client 600 orders; INV1; `gave-up` count <= 1% |
| S9 | `docker compose -f infra/compose/kafka.yml stop redpanda` / `start redpanda` | audit client during the outage; after restore wait 120 s; INV4, INV5 |
| S10 | `ctl.sh kill9 notifier; sleep 2; ctl.sh start notifier` at 60, 90 and 120 s; at 150 s produce `echo '{not json' \| docker compose -f infra/compose/kafka.yml exec -T redpanda rpk topic produce order-events` | INV5; `rpk topic consume order-events.dlq -n 1 -o start` returns the poison message; lag 0 |
| S11 | the load profile of 3.3 | goodput per second from the `--out` records during 35 s to 95 s: at least 80% of the knee rate; `jq` over the writes report: SLI >= 99% |
| S12 | at 60 s `curl -X POST localhost:8000/admin/routes -d '{"orders":{"v1":95,"v2":5}}'` with v2 started with `FAULT_RATE=0.5` (an environment variable your `orders` reads to fail that fraction of requests); then the expand/backfill/switch/contract of Lab 8 with a rename of `orders.amount_cents` to `orders.amount_minor` under the steady write load | the rollout controller (a script you write: poll the canary's `http_requests_total{code=~"5.."}` ratio every 5 s; at ratio > 5% over at least 50 requests set the weight to 0) sets the weight to 0 within 60 s; `lock_timeout` appears in every DDL (grep your migration scripts); both application versions pass a read/write smoke test between expand and contract |

The master regression `accept/run-all.sh` runs S1 to S12 in order, runs `accept/invariants.sql` after each, collects the exit codes, and prints one line per scenario (PASS or FAIL) and a summary. It must work from a fresh `docker compose down -v` plus the seed commands of 1.2 using only documented steps.

---

## 6. Milestones

| M | Sessions | Work | Done when |
|---|---|---|---|
| M0 | 1 | Stand up the fragile baseline (your implementation of the contracts with defects F1 to F12 left in) with infra stacks, schema, seed, `ctl.sh`, and `payments` as `sdm backend`. | `curl $GW/api/catalog/1` and an order POST work; `accept/invariants.sql` returns nothing on a quiet system; you can start and kill each service via `ctl.sh`. |
| M1 | 1 | Metrics (R23), steady-state load (3.1), capacity (3.2), the audit client, SLO definitions and edge SLIs (R24). Measure baseline p50/p99 for reads and writes; declare `C_read`, `C_write`. | A one-page baseline report with percentiles, knee, declared capacities, and the first run of S1-S12 **against the baseline** showing which fail (each defect F1-F12 demonstrated by at least one failing assertion). |
| M2 | 1 | Timeouts and deadlines (R1-R4); `/ready` semantics (R15). | S3 passes; S1 passes the isolation part. |
| M3 | 1-2 | Retry policy, budgets, jitter (R5-R7); idempotent orders, idempotent reservations, charge log (R8-R11); reaper. | S2 and S8 pass; INV1-INV3, INV6-INV7 pass after a 10-minute mixed run. |
| M4 | 1 | Bulkheads, breakers, shedding by request class (R12-R14). | S1 passes fully; S11 passes. |
| M5 | 1 | Degradation chain and cache protection (R16-R17). | S4, S5, S6 pass. |
| M6 | 1-2 | Outbox, relay, idempotent consumer, DLQ (R18-R21). | S7, S9, S10 pass; INV4, INV5 pass; the audit check passes after S7. |
| M7 | 1 | Change safety: canary routing, rollout controller, online migration (R22). | S12 passes. |
| M8 | 1 | Game day: run `accept/run-all.sh` from scratch, **in a random order** of scenarios chosen by a script (so you cannot tune for the sequence), plus one surprise (a combination: for example S5 during S1). Fix what breaks. | All 12 pass twice in a row on a clean start; the combination is documented with its outcome. |
| M9 | 1-2 | Write-ups: design doc, 12 postmortems, runbooks, alerts, error budget policy, hypothesis log (R25-R30). | Deliverables in section 8 complete; a peer (or you after two days) can follow a runbook cold and mitigate S4 within 10 minutes. |

---

## 7. Stretch goals

1. **Shuffle sharding of tenants.** Add a `tenant` header and run 8 order-worker pools; assign each tenant 2 of 8 workers (28 combinations). Show that a poison tenant (requests that always time out) affects at most the tenants sharing both of its workers (1/28 in expectation) and that a client that retries across its two workers recovers.
2. **Adaptive concurrency limits.** Replace the static limit at the gateway with an AIMD limit driven by observed latency, and show on S11 that it converges without hand-tuning; compare goodput to your static limit.
3. **Hedged reads.** Hedge catalog reads at the observed p95 against a second `inventory` instance, gated by the same retry budget; show p99.9 improves under a gray failure (one inventory instance with `error_rate` or latency injected) and that hedging switches off under S11.
4. **Active-passive DR.** Take WAL-archived base backups every 10 minutes and a restore into a second Postgres; run a restore drill with the audit data and measure achieved RPO and RTO against a stated target (as in Lab 7). Add the restore drill to the regression run.
5. **Automatic rollback by SLO.** Wire the rollout controller to multi-window burn rates computed from Prometheus (`infra/compose/observability.yml`) rather than a script threshold.
6. **Failure of the tooling.** Run a game day where the dashboards are unavailable (stop Prometheus and Grafana) and the on-call must use only `curl /metrics` and the runbooks.
7. **Cellular deployment.** Run two complete copies of `gateway + orders + inventory` over the same Postgres/Redis/broker but partitioned by user id; show that S12's bad release affects only one cell's users.

---

## 8. Deliverables

1. **Code and configuration** for the five services (or your stubs), `project/app.yml`, `project/ctl.sh`, `project/schema.sql`, and all scripts. A `README` with exact commands to bring up the whole system and run the regression from nothing.
2. **`chaos/`** with `lib.sh`, `audit-writer.sh`, `s01.sh` to `s12.sh`, and `accept/run-all.sh` and `accept/invariants.sql`.
3. **Design document**, `design.md`, following `templates/design-doc.md` with exactly these headings and the content below:

   | Heading | Required content for this project |
   |---|---|
   | 1. Summary | the system, the 12-scenario result table (before and after), the three biggest changes |
   | 2. Requirements (2.1 to 2.4) | goals, the functional contract, SLO-R/W/N/D as non-functional requirements, non-goals (for example "no multi-region") |
   | 3. Estimation | request rates, Little's-law worker and bulkhead sizing for each dependency, retry-load arithmetic (`(1+r)^n` before, `1.1^n` after), outbox and notification volume, Postgres connections, storage |
   | 4. API | the HTTP and event contracts, status codes, headers (`Idempotency-Key`, `X-Deadline-Ms`, `Retry-After`, `X-Degraded`) |
   | 5. Data model (5.1 to 5.3) | access patterns, a real ERD (Mermaid `erDiagram`) of the tables in 1.2 with keys and cardinalities, schema decisions (unique keys, partial index on `outbox`, why `charge_log` exists) |
   | 6. Architecture (6.1, 6.2) | a request-flow sequence diagram for the happy path and for S1, the layered defence of lesson section 18 for each dependency, responsibilities per service |
   | 7. Trade-offs considered | at least five decisions with alternatives (retry layer, breaker granularity, stale-serving window, outbox vs transactional publish, shed vs queue, `/ready` semantics, DB pool size) |
   | 8. Failure analysis (8.1 to 8.3) | 8.1 overload behaviour (S11 results, the capacity-vs-load view); 8.2 data loss and consistency risks (outbox, idempotency, the unknown charge outcome, what the stand-in PSP cannot prove); 8.3 security and abuse (idempotency key abuse, header trust at the gateway, retry-storm abuse); a table mapping all 12 scenarios to the mechanism that contains each |
   | 9. Capacity plan | knee, declared capacities, N-1 headroom, what happens at 150% and 300%, cost of each mitigation (bulkhead size vs throughput) |
   | 10. Rollout | how a change to this system reaches production safely (canary, flags, migration order, rollback criteria) |
   | 11. Open questions | at least five honest unknowns (for example, how the real PSP behaves on duplicate charge keys) |
   | Appendix A. Experiments and measurements | the baseline evidence for F1-F12, the capacity run, the hypothesis log with refuted predictions, all 12 result tables |
   | Appendix B. References | the lesson sections and papers you relied on |

4. **Twelve postmortem-style write-ups**, `postmortems/s01.md` to `s12.md`, from `templates/postmortem.md`, each describing the *baseline's* behaviour under the scenario (as if it had happened in production): summary, impact in SLO budget terms (compute the 30-day budget consumed: bad requests / budget), timeline from your measured data, contributing factors (at least three per scenario; avoid ending on a person or a single cause), what went well and badly, where you got lucky, and action items that cite requirement numbers (R1 to R30). In the root-cause section, replace "five whys" with a contributing-factors list as in lesson section 16.3.
5. **Runbooks**, `runbooks/*.md` from `templates/runbook.md`, at least one per alert (R25) and one covering S4 end to end.
6. **Alert rules and the error budget policy** (R25, R30).
7. **The hypothesis log** (R29) and one **game-day report**: what you injected, what you predicted, what happened, what you changed.

---

## 9. Grading rubric

Score each criterion 1 to 4 and multiply by its weight. 1 = missing or only claimed; 2 = works on the happy path or partially evidenced; 3 = meets the requirements with evidence; 4 = exemplary (evidence, insight beyond the brief, and reproducible by someone else). Total 100 points; 70 is a pass; 85 or more is strong.

| Criterion (weight) | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Scenario coverage and automation (20) | fewer than 6 scenarios have a script | 6-9 scripted; scripts need manual steps or do not restore | all 12 scripted, assertions from data, always restore, run-all works from clean | also randomized order, a combination scenario, abort guards tested, runtime under 60 min and flake rate under 5% over 10 runs |
| Correctness and data safety (20) | invariants violated in at least one scenario | invariants hold in simple scenarios; duplicates or loss in S7 to S10 | INV1-INV7 and the R21 audit pass after every scenario, including S7-S10 | also demonstrates why each invariant would fail without its mechanism (negative test with the mechanism disabled) |
| Overload and isolation (15) | S1 or S11 fail | passes S1 or S11 only with settings tuned to the test | S1, S3, S11 pass; limits sized by Little's law in the doc | adds an adaptive limit or a measured comparison of two shedding policies; shows no metastable state at 5x and at 10x |
| SLO measurement and observability (10) | SLIs read from internals; no edge numbers | edge SLIs exist but windows or definitions are wrong (for example latency not part of good) | R23-R25 met; burn-rate arithmetic correct; baseline versus hardened comparisons | alert rules replayed against recorded data and shown to fire at the right time and not on noise |
| Design document (15) | template headings missing or generic | headings present; estimation lacks numbers; trade-offs one-sided | all headings with specific content; every number derived and checked; real ERD and sequence diagrams | trade-offs name the option not chosen with its cost; open questions are real; a reader could rebuild the system from it |
| Postmortems and learning (10) | narrative stories; one root cause | structured but blame lands on a component or person | contributing factors (3 or more) per scenario, impact in budget terms, measurable action items mapped to requirements | action items prioritised by measured budget burn; patterns across scenarios identified (for example, three scenarios share one missing deadline) |
| Runbooks and operability (5) | not present | present but not tested | a cold reader mitigates S4 in 10 minutes using only the runbook | runbook steps automated where safe; includes a "tooling is down" path |
| Calibration (hypothesis log) (5) | no predictions recorded | predictions recorded after the fact | predictions before each run; at least 3 refuted and analysed | predictions include numeric ranges; calibration summarised; model of the system updated accordingly |

Self-assessment shortcut: if you cannot run `accept/run-all.sh` on a machine that has only Docker, `sdm`, `curl`, `jq` and your language toolchain, cap the score of the first criterion at 2.
