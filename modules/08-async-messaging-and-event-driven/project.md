# Module 08 project: an order-processing pipeline that survives chaos, with an end-state auditor

Duration: 4-6 sessions of 2-3 hours after the seven lesson days (the lesson's day 7 starts it). Language: **any**. Nothing in this project requires a particular language or framework. The system is specified by its HTTP APIs, SQL views, CLI behaviour and metrics; you choose how to build it. Code you write is yours; the tools (`sdm`, Postgres, Redpanda, `rpk`) are provided.

---

## 1. Scenario

You are the owner of the checkout back end for an online shop. When a customer places an order the company must charge the card, reserve stock, create a shipment and send a confirmation, in that business sequence, across four services that deploy independently and use different database schemas. Today it is one synchronous request that calls the four in turn; it times out at peak, and last quarter reconciliation found three kinds of damage: orders that were charged but never shipped, orders that were charged twice after a gateway retry, and stock that was reserved for orders that no longer existed.

Your job is to replace it with an asynchronous pipeline:

```
order placed -> payment -> inventory -> shipping -> notification
```

built with the **transactional outbox** (no dual writes), **idempotent consumers** (inbox), and a **saga with compensations** (payment is refunded and stock released when a later step fails). You will prove it by running 1,000,000 generated orders through it while faults are injected at random (connection drops, latency, black holes, partitions, process kills, a broker pause, a database restart) and then running an **end-state auditor** that reads the final state of every service and proves there are no lost, duplicated or inconsistent orders.

The deliverable that matters is the proof: a repeatable run whose auditor output is "0 violations", together with a design document that explains why that is not luck.

### 1.1 Terminology fixed for this project

* **Order**: a customer request with `order_id` (64-bit integer from the generated data), `user_id`, `amount_cents`, and one or more lines `(product_id, quantity)`.
* **Terminal states**: `COMPLETED` (charged, reserved, shipped, confirmation sent) and `CANCELLED` (nothing charged net, nothing reserved net, no shipment, cancellation notice sent). No other state is acceptable at the end of a run.
* **Business rules** (deterministic, so that outcomes are checkable): payment **declines** every order whose `order_id` is divisible by 50 (2%), never retries a decline, and a decline cancels the order. Inventory **rejects** an order if any line's stock is insufficient. Stock is set by the loader (section 3): 20 **scarce** products (ranks 101-120 by demand in the generated data) get an initial stock of 60% of their total demanded quantity, so stock-outs are guaranteed, and every other product gets 10,000,000 so it never runs out. Oversell protection is therefore exercised by data, and the number of stock-out cancellations is stable across runs of the same seed.
* **Effect**: a durable state change in a service's own tables that the auditor reads (a charge, a refund, a reservation, a release, a shipment, a notification).

---

## 2. Requirements

Numbered and testable. "Must" requirements are graded; "should" are for the top rubric levels.

### 2.1 Functional

| ID | Requirement | Test |
|---|---|---|
| FR1 | `POST /orders` with header `Idempotency-Key: <order_id>` accepts an order and returns `202` with `{"order_id":n,"state":"PENDING"}` after the order and its first event are durably stored. A repeat with the same key and the same body returns `202` with the current state and creates nothing. The same key with a different body returns `409`. | A1 |
| FR2 | `GET /orders/{id}` returns `{"order_id","state","updated_at"}`; `404` for unknown ids. State is one of `PENDING`, `PAID`, `RESERVED`, `SHIPPED`, `COMPLETED`, `CANCELLING`, `CANCELLED` (you may add more intermediate states; terminal states are fixed above). | A1, A9 |
| FR3 | The happy path executes payment, inventory, shipping, notification in that order, driven by events from a broker (topic names are yours). `POST /orders` must not wait for any downstream step. | A2 |
| FR4 | Payment: charge exactly once per order, decline the orders defined in 1.1, record the charge with a unique `provider_ref`. | A5 |
| FR5 | Inventory: reserve each line's quantity atomically for the whole order (all lines or none); never let stock go below zero. | A5, A6 |
| FR6 | Shipping: create at most one shipment per order, only for orders whose payment and reservation both succeeded. | A5 |
| FR7 | Notification: send exactly one message per order of the right kind (`confirmation` for `COMPLETED`, `cancellation` for `CANCELLED`) to the mail sink (2.3). | A5 |
| FR8 | Compensation: if payment declines, nothing is reserved. If inventory rejects or fails permanently after payment, the payment is refunded. If shipping fails permanently after reservation, the stock is released and the payment refunded. Compensations are retried until acknowledged. | A7 |
| FR9 | **Outbox**: no service publishes to the broker directly from a request or consumer handler. Every event is written to an outbox table in the same database transaction as the state change that caused it, and published by a relay. | A4 (review) |
| FR10 | **Inbox/idempotent consumers**: each consumer records the message ID of every message it processes in the same transaction as the effect; a redelivered message has no second effect. | A3 |
| FR11 | Poison and exhausted messages go to a dead-letter topic with provenance (original topic, partition, offset, error, attempts); the pipeline does not stall on them. A systemic failure (more than 5% of the last 200 results failing) pauses consumption instead of dead-lettering. | A8 |
| FR12 | Every step has a timeout: an order that has not reached a terminal state within 120 s of placement while the system is healthy is escalated by a reaper (retry the step or compensate). | A9 |

### 2.2 Audit interface (fixed, so the auditor is generic)

All five logical services may share one Postgres (the `postgres.yml` stack), each owning its own schema (for example `orders`, `payment`, `inventory`, `shipping`, `notify`). Whatever your internal tables are, you must expose **read-only views in schema `audit`** with exactly these columns (types may be any compatible ones):

| View | Columns | One row per |
|---|---|---|
| `audit.orders` | `order_id bigint, state text, amount_cents bigint, updated_at timestamptz` | order known to the order service |
| `audit.payments` | `order_id bigint, kind text ('charge' or 'refund'), amount_cents bigint, provider_ref text` | successful payment effect |
| `audit.reservations` | `order_id bigint, product_id bigint, qty bigint, kind text ('reserve' or 'release')` | stock effect |
| `audit.stock` | `product_id bigint, initial_qty bigint, current_qty bigint` | product |
| `audit.shipments` | `order_id bigint, shipment_id text, kind text ('create' or 'cancel')` | shipment effect |
| `audit.notifications` | `order_id bigint, kind text ('confirmation' or 'cancellation'), request_count bigint` | distinct notification accepted by the mail sink (`request_count` is how many raw requests the sink received for it) |
| `audit.outbox_pending` | `service text, n bigint` | service, number of unpublished outbox rows |
| `audit.dlq_depth` | `n bigint` | single row: records in the dead-letter topic not yet resolved |

The mail sink is a small HTTP service you write: `POST /send` with header `Idempotency-Key: <order_id>:<kind>` records one notification per distinct key and counts raw requests, mimicking a provider that deduplicates on a key. (Real SMTP cannot be made exactly-once; this is what a provider with idempotency keys gives you.)

### 2.3 Non-functional and constraints

| ID | Requirement |
|---|---|
| NFR1 | The pipeline carries 1,000,000 orders in one run with 0 auditor violations (all of 4.2). |
| NFR2 | Intake SLO: `POST /orders` p99 below 100 ms at 1,000 orders/s with no faults; p99 below 500 ms under the fault schedule. Intake never waits for downstream services. |
| NFR3 | Pipeline SLO: with no faults, p99 time from `202` to terminal state below 30 s at 1,000 orders/s. After the last injected fault clears, all orders reach a terminal state within 10 minutes. |
| NFR4 | Run-level SLO: 1M orders and the settling period complete in under 60 minutes on a laptop (quick path) with all faults enabled. |
| NFR5 | No component may hold state only in memory that is required for correctness; any process may be killed with `SIGKILL` at any instruction. |
| NFR6 | Observability: each service exports counters `events_processed`, `duplicates_skipped`, `retries`, `dlq_published`, `outbox_pending`, and consumer lag per group is visible from `rpk group describe`. Include correlation ids (the `order_id`) in all logs. |
| C1 | Broker: Redpanda from `infra/compose/kafka.yml`. Database: Postgres 16 from `infra/compose/postgres.yml`. |
| C2 | Faults are injected only with `sdm proxy`, `docker pause|stop|restart`, `kill -9`, and `sdm backend` stand-ins; not by editing your code. |

---

## 3. Load profile and data (sdm commands)

Fixed seeds; the same data must produce the same expected-state files on every run.

```sh
export PATH="$PWD/tools/target/release:$PATH"
mkdir -p /tmp/m08p && cd /tmp/m08p

# 1. Master data and the order stream (quick path: 1M orders; full path: replace 1m with 20m and use a bigger stock/DB budget)
sdm gen products    --count 20000 --seed 8003 --out products.csv                  # id,sku,title,category,price_cents,currency,stock,created_at
sdm gen orders      --count 1m --seed 8001 --users 200000 --user-skew zipf:1.1 --no-header --out orders.csv
sdm gen order-items --orders 1m --products 20000 --items-per-order mean:3 --product-skew zipf:1.1 --seed 8002 --no-header --out items.csv

# 2. Scarce products: ranks 101-120 by total demanded quantity; stock = 60% of demand (floor). All others: 10,000,000.
awk -F, '{q[$3]+=$4} END{for(p in q) print q[p], p}' items.csv | sort -rn | sed -n '101,120p' \
  | awk '{print $2","int($1*0.6)}' > scarce_stock.csv          # product_id,initial_stock (loader applies it)

# 3. Expected-state files for the auditor (id,total / order,product,qty)
cut -d, -f1,4  orders.csv > expected_orders.csv                 # order_id,amount_cents
cut -d, -f1,3,4 items.csv > expected_items.csv                   # order_id,product_id,quantity
sdm util checksum expected_orders.csv                            # record in your design doc
wc -l orders.csv items.csv                                       # rows (items is roughly 3x orders)
```

**Submitter** (you write it; any language). Reads `orders.csv` and `items.csv`, posts one `POST /orders` per order with `Idempotency-Key: <order_id>`, at a configurable constant rate or a profile `--rate 1000`, with `--concurrency 256`. A request that fails (timeout, connection error, 5xx) is retried with the **same** key (full jitter, at most 10 attempts). It appends `order_id` to `acked.txt` only after receiving a `202`. Acceptance: at the end `acked.txt` has no duplicates, and `GET /orders/{id}` works for every acked id.

Schedule for the 1M run (quick path):

| Phase | Time | Rate | Faults |
|---|---|---|---|
| Warm-up | 0-2 min | 200/s ramp to 1,000/s (about 72,000 orders) | none |
| Steady | 2-6 min | 1,000/s (240,000 orders) | none (the **SLO measurement window**) |
| Chaos | from minute 6 until submission ends (about 10-11 min) | 1,000/s, plus a 30 s burst at 3,000/s at minute 10 (90,000 orders) | random schedule, see 3.1 |
| Drain | after submit ends | 0 | faults off; wait for terminal states (max 10 min) |
| Audit | after drain | 0 | run the auditor |

(Total submit time is about 16-17 minutes: 72,000 + 240,000 orders in the first 6 minutes and the remaining 688,000 including the burst afterwards. The point is that chaos overlaps real load; if your system cannot sustain 1,000/s, lower the rate and say so in the design doc.)

Read-side load, in parallel, with the standard generator (open loop):

```sh
# status polling of random orders (ids 1..1000000): ids file made once
seq 1 1000000 | sed 's#^#/orders/#' > status-paths.txt
sdm load http --url http://localhost:8100 --path-file status-paths.txt --rps 200 --duration 25m \
   --timeout 2s --report json --out status.jsonl > status-report.json
```
`GET /orders/{id}` for ids not yet submitted returns `404`; count those separately (`status_counts`).

### 3.1 Chaos schedule

Give each of the faults below a probability and run a script (bash, any language) that every 20-60 s picks one using a fixed seed (for example `RANDOM=8004` in bash, or your language's seeded PRNG) and logs `time,fault,target,duration` to `chaos.log` so that a failing run can be replayed.

Topology required for fault injection: the HTTP calls between services and each service's connection to Postgres pass through `sdm proxy` instances (for example order-to-payment on `:19001`, each service's DB link on `:15501`-`:15505`, admin ports `:19091...`, `:15591...`).

| Fault | How | Duration |
|---|---|---|
| Drop connections | `curl -X POST http://localhost:ADMIN/faults -d '{"drop_rate":0.1}'` on a random proxy | 10-30 s |
| Latency | `{"latency_ms":300,"jitter_ms":200}` | 10-30 s |
| Black hole | `{"blackhole":true}` on one link | 5-15 s |
| Refuse | `{"refuse":true}` | 5-10 s |
| Partition a service from its DB | `{"partition":true}` on its DB proxy | 5-20 s |
| Kill a service process | `kill -9` of one instance (supervisor restarts it) | immediate |
| Broker pause | `docker pause sdm-redpanda` then `docker unpause` | 10-30 s |
| Database restart (once per run) | `docker restart sdm-postgres` | about 10 s |
| Slow consumer | your service's own throttle endpoint, or `kill -STOP` / `kill -CONT` | 10-30 s |

Clear faults with `curl -X DELETE http://localhost:ADMIN/faults`. Disclosure: `kill -9` of a process mid-transaction and `docker restart` of Postgres test your crash-recovery, not just your retries.

---

## 4. SLOs and the auditor

### 4.1 SLOs (recap)

| SLO | Target | Window |
|---|---|---|
| Intake availability | at least 99.5% of `POST /orders` first attempts succeed (202) | Steady phase: 100% expected; chaos phase: 99.5% |
| Intake latency | p99 < 100 ms (steady), < 500 ms (chaos) | measured by the submitter or `sdm load http` |
| Time to terminal | p99 < 30 s (steady) | `terminal_at - accepted_at` per order |
| Drain | all orders terminal within 10 min after the last fault clears | after chaos |
| Correctness | 0 violations | final |

### 4.2 End-state invariants (what the auditor must check)

Load `expected_orders.csv`, `expected_items.csv` and `acked.txt` into scratch tables, then run one query per invariant; every query must return zero rows (or the stated value).

| ID | Invariant |
|---|---|
| I1 | **No lost orders**: every acked `order_id` exists in `audit.orders`. |
| I2 | **No duplicate orders**: `audit.orders` has one row per `order_id`. Every `order_id` in `audit.orders` is in the expected set. |
| I3 | **Terminal**: every order is `COMPLETED` or `CANCELLED`. `audit.outbox_pending` is 0 for every service and `audit.dlq_depth` is 0 (or each remaining DLQ record is explained in the report). |
| I4 | **Payments**: for `COMPLETED`, exactly one charge and net amount = `amount_cents`; for `CANCELLED`, net amount = 0 and at most one charge and at most one refund; every `provider_ref` is unique; the orders divisible by 50 are `CANCELLED` with no charge. |
| I5 | **Inventory**: for `COMPLETED`, net reservation per product = expected quantity and exactly one reserve row per `(order, product)`; for `CANCELLED`, net 0. |
| I6 | **Shipping**: for `COMPLETED`, exactly one `create` and no `cancel`; for `CANCELLED`, net shipments = 0. |
| I7 | **Notifications**: exactly one distinct notification per order, of the kind matching the state. `request_count` may exceed 1 (it measures redelivery). |
| I8 | **Stock conservation**: for every product `initial_qty - net_reserved = current_qty` and `current_qty >= 0`; scarce products are never oversold. |
| I9 | **Money conservation**: the sum of net payments over all orders equals the sum of `amount_cents` of `COMPLETED` orders. |

A sketch of the core queries (adapt names to your scratch tables `acked(order_id)`, `expected_orders(order_id, amount_cents)`, `expected_items(order_id, product_id, quantity)`; each returns offending rows):

```sql
-- I1 lost
SELECT a.order_id FROM acked a LEFT JOIN audit.orders o USING (order_id) WHERE o.order_id IS NULL;

-- I2 duplicate or unexpected
SELECT order_id, count(*) FROM audit.orders GROUP BY order_id HAVING count(*) > 1
UNION ALL
SELECT o.order_id, 0 FROM audit.orders o LEFT JOIN expected_orders e USING (order_id) WHERE e.order_id IS NULL;

-- I3 non-terminal
SELECT order_id, state FROM audit.orders WHERE state NOT IN ('COMPLETED', 'CANCELLED');

-- I4 payments
WITH pay AS (
  SELECT order_id,
         count(*) FILTER (WHERE kind = 'charge') AS charges,
         count(*) FILTER (WHERE kind = 'refund') AS refunds,
         coalesce(sum(amount_cents) FILTER (WHERE kind = 'charge'), 0)
           - coalesce(sum(amount_cents) FILTER (WHERE kind = 'refund'), 0) AS net
  FROM audit.payments GROUP BY order_id)
SELECT o.order_id, o.state, o.amount_cents, p.charges, p.refunds, p.net
FROM audit.orders o LEFT JOIN pay p USING (order_id)
WHERE coalesce(p.charges, 0) > 1 OR coalesce(p.refunds, 0) > 1
   OR (o.state = 'COMPLETED' AND (coalesce(p.charges, 0) <> 1 OR coalesce(p.net, 0) <> o.amount_cents))
   OR (o.state = 'CANCELLED' AND coalesce(p.net, 0) <> 0)
   OR (o.order_id % 50 = 0 AND (o.state <> 'CANCELLED' OR coalesce(p.charges, 0) <> 0));

-- I5 inventory
WITH res AS (
  SELECT order_id, product_id,
         sum(CASE kind WHEN 'reserve' THEN qty ELSE -qty END) AS net,
         count(*) FILTER (WHERE kind = 'reserve') AS reserves
  FROM audit.reservations GROUP BY order_id, product_id),
want AS (
  SELECT order_id, product_id, sum(quantity) AS qty FROM expected_items GROUP BY order_id, product_id)
SELECT w.order_id, w.product_id, o.state, w.qty, coalesce(r.net, 0) AS net, coalesce(r.reserves, 0) AS reserves
FROM want w JOIN audit.orders o USING (order_id) LEFT JOIN res r USING (order_id, product_id)
WHERE coalesce(r.reserves, 0) > 1
   OR (o.state = 'COMPLETED' AND coalesce(r.net, 0) <> w.qty)
   OR (o.state = 'CANCELLED' AND coalesce(r.net, 0) <> 0);

-- I8 stock conservation
SELECT s.product_id, s.initial_qty, s.current_qty, coalesce(n.net, 0) AS net
FROM audit.stock s
LEFT JOIN (SELECT product_id, sum(CASE kind WHEN 'reserve' THEN qty ELSE -qty END) AS net
           FROM audit.reservations GROUP BY product_id) n USING (product_id)
WHERE s.initial_qty - coalesce(n.net, 0) <> s.current_qty OR s.current_qty < 0;

-- I9 money
SELECT (SELECT coalesce(sum(CASE kind WHEN 'charge' THEN amount_cents ELSE -amount_cents END), 0) FROM audit.payments) AS paid,
       (SELECT coalesce(sum(amount_cents), 0) FROM audit.orders WHERE state = 'COMPLETED') AS completed;   -- equal
```

The **auditor** is a script (`audit.sh` or any language) that: waits until `audit.outbox_pending` is 0 and no order changed state for 60 s (or a 10-minute timeout), runs all invariant queries, prints a JSON summary `{"checked": n, "violations": {"I1":0,...}, "state_counts": {...}}`, writes offending rows to `violations/<id>.csv`, and exits 0 only if every count is 0. Also print counters showing the run was non-trivial (see A10): total faults injected, redeliveries observed (`request_count > 1`), duplicates skipped by inbox, DLQ records, saga compensations (refunds issued).

---

## 5. Milestones

| M | Deliverable | Done when |
|---|---|---|
| M0 | Design skeleton and estimation | Design doc sections 1-3 and the API list are written, with the capacity estimate for 1,000 orders/s (events per order, DB writes per order, partitions) and the choice orchestration vs choreography justified in an ADR. |
| M1 | Intake and data | `POST /orders` and `GET /orders/{id}` pass A1; the `audit.orders` view exists; the submitter works against it; `acked.txt` matches rows. 10,000 orders succeed with no downstream services. |
| M2 | Outbox and relay | Order creation writes the order and the `OrderPlaced` outbox row in one transaction; the relay publishes to the broker; kill -9 of the order service at 1% of requests (with a crash hook or `kill`) loses no event (A4). |
| M3 | Payment and inventory consumers with inbox | A3 passes: redelivering every message twice (reset the group offset) changes no effect row. Happy path through payment and inventory with 100,000 orders passes I4, I5. |
| M4 | Shipping, notification, mail sink, terminal states | 100,000 orders, no faults: all `COMPLETED` or `CANCELLED` (declines); the full auditor passes. |
| M5 | Compensation saga | A7: forced failures at each step end with consistent compensation; scarce-product orders produce stock-out cancellations with refunds. |
| M6 | Retries, DLQ, breaker, reaper | A8 and A9 pass: poison messages dead-lettered, systemic failure pauses, stuck orders reaped. |
| M7 | Chaos at 1M | Full 1M run under the chaos schedule: the auditor reports 0 violations; SLOs in 4.1 measured and reported; run twice with two chaos seeds. |
| M8 | Design doc, runbook and write-up | All deliverables in section 7 complete, a one-page runbook for "orders stuck", "lag rising", "DLQ non-empty". |

Suggested session plan: S1 = M0-M1 (and the data), S2 = M2-M3, S3 = M4-M5, S4 = M6, S5 = M7, S6 = M8 plus stretch.

---

## 6. Acceptance tests

Run from the repo root with the stacks up (`kafka.yml`, `postgres.yml`, optionally `observability.yml`). Each test is a script you commit under `acceptance/`; the command lines below say what it does.

**A1: API contract and idempotent intake.**
```sh
curl -si -X POST localhost:8100/orders -H 'Idempotency-Key: 7' -H 'Content-Type: application/json' \
  -d '{"order_id":7,"user_id":3,"amount_cents":1999,"lines":[{"product_id":21,"quantity":2}]}'     # 202, state PENDING
# repeat identical -> 202, psql: exactly one row for order 7
curl -si -X POST localhost:8100/orders -H 'Idempotency-Key: 7' -d '{"order_id":7,"amount_cents":5}'  # 409
curl -si localhost:8100/orders/999999999                                                             # 404
sdm load http --url http://localhost:8100/orders/7 --rps 500 --duration 10s     # read path sanity: 200, p99 < 50 ms
```
Pass: statuses as stated, one order row, no 5xx.

**A2: Intake does not depend on downstream.** Stop payment and inventory services (kill the processes); submit 20,000 orders at 500/s; all must be `202` with p99 < 100 ms; restart the services; within 10 minutes all 20,000 are terminal. Auditor passes on this subset (use a filter on `order_id` range).

**A3: Duplicate delivery changes nothing.** After a completed 100,000-order run, run `rpk group describe` to note the group; reset each consumer group to offset 0 (`docker compose -f infra/compose/kafka.yml exec -T redpanda rpk group seek <group> --to start`, or delete the groups and restart consumers from `earliest`), restart consumers, wait for lag 0. Before and after, `sdm util checksum` the exported `audit.payments`, `audit.reservations`, `audit.shipments` (`COPY (...) TO STDOUT WITH CSV`) are equal and `duplicates_skipped` increased by about the number of replayed messages.

**A4: Outbox atomicity.** Run with a crash hook after the order commit and before the relay publishes (`kill -9` the order service at random during a 50,000-order run, at least 200 kills). Query: orders with no `OrderPlaced` event consumed downstream must be 0: compare `SELECT order_id FROM audit.orders` with the set of order ids for which the payment service has an inbox row. Also run `SELECT count(*) FROM audit.outbox_pending` at the end: 0. Reviewer check: grep your code for broker publish calls outside the relay.

**A5: Happy path invariants.** The first 100,000 orders (`head -100000` of the data files), no faults. The auditor passes I1-I9. The number of `CANCELLED` orders is the count of ids divisible by 50 (2,000) plus stock-out cancellations (document the number; it depends only on the data and on processing order, so it varies slightly between runs, while invariants do not).

**A6: Oversell.** Insert an extra product 20001 with stock 1,000. Submit 5,000 concurrent orders (ids outside the generated set, none divisible by 50), each for 1 unit of product 20001: exactly 1,000 reservations survive net, the other 4,000 end `CANCELLED` and refunded, and `audit.stock` for product 20001 shows `current_qty = 0`. Repeat while killing the inventory service randomly. Auditor invariants I4-I8 hold for these orders (give the auditor an `expected_items` extension for them).

**A7: Compensation under forced failure.** Using a test hook (an env var or an admin endpoint of your shipping service, specified in the design doc) make shipping fail permanently for orders divisible by 7. Submit 10,000 orders: all orders divisible by 7 and not divisible by 50 end `CANCELLED` with charge and refund, reserve and release; all others per the normal rules. Auditor passes.

**A8: Poison and systemic failure.** Produce 10 malformed records into each input topic (with `rpk topic produce`); the consumers dead-letter exactly 10 per topic with provenance and the main flow is unaffected (lag does not stall). Then make the payment link return errors (`sdm proxy ... refuse`) for 60 s under load: `dlq_published` for valid messages must be 0 (the breaker paused the consumers); lag grows, then drains within 3x the outage duration after it clears.

**A9: Reaper.** Delete one specific outbox row of a placed order (simulating a lost command) for 100 orders chosen at random while the system runs; each order is eventually reaped and reaches a terminal state in less than 3 minutes. The auditor passes (the reaper must not create duplicates).

**A10: The full run.** `./run_all.sh` does: reset databases and topics, load the data, start the services, start the submitter, the chaos script (seed 8004), the status poller, wait for drain, run the auditor, print a report. It must finish in under 60 minutes and exit 0. The report must show that the run was non-trivial: at least 100 faults injected (from `chaos.log`), at least 50 process kills, `duplicates_skipped > 0` in at least three services, at least one notification with `request_count > 1`, and at least 500 compensations (refunds or releases) from stock-outs, besides the 2% declines. Run it with seeds 8004 and 8005; both must pass.

**Negative control (required).** Introduce one deliberate bug in your pipeline (for example, charge before saving the inbox row in a separate transaction, or publish directly instead of via the outbox) and show that the auditor detects it under the chaos run. An auditor that has never failed has not been shown to work. Commit the bug as a patch plus the failing auditor output.

---

## 7. Deliverables

1. Source code and compose/supervisor files to run everything with one command (`run_all.sh`), in any language.
2. `design.md` following `templates/design-doc.md`, with all headings: 1 Summary; 2 Requirements (2.1 Context and goals, 2.2 Functional, 2.3 Non-functional, 2.4 Non-goals and constraints); 3 Estimation; 4 API; 5 Data model (5.1 Access patterns, 5.2 ERD, 5.3 Schema decisions); 6 Architecture (6.1 Request flows, 6.2 Component responsibilities); 7 Trade-offs considered (at least: queue vs log, orchestration vs choreography, polling relay vs CDC, partition key and count); 8 Failure analysis (8.1 Overload, 8.2 Data loss and consistency, 8.3 Security and abuse); 9 Capacity plan; 10 Rollout; 11 Open questions; Appendix A experiments (commands with seeds, results) and B references. Specific content required:
   * Estimation: events per order, messages/s at peak, outbox and inbox write amplification, retention sizing (`msgs/s x bytes x retention`), partitions from `P >= max(T/Tp, T/Tc)`.
   * A Mermaid state machine of the saga with the pivot marked and a table of every compensation.
   * A failure table with at least 15 rows (each service dying, each link partitioned, broker pause, DB restart, poison message, duplicate delivery, slow consumer, zombie consumer) with detection metric, blast radius, mitigation, and whether you tested it (test id).
   * Sections 7 and 8 must cite measurements from your runs.
3. `acceptance/` scripts A1-A10 and the negative-control patch.
4. `audit.sh` (or equivalent) and a sample passing report plus the failing report from the negative control.
5. `chaos.log` and run reports for the two seeds, including the SLO measurements (latency histograms from `sdm util histogram` on per-order timings, intake p99 from `sdm load http` or your submitter).
6. A runbook (one page) for three alerts: lag high, DLQ depth above zero, orders stuck in non-terminal state.
7. A short postmortem (template `templates/postmortem.md`) of the most interesting failure the auditor found during your development.

---

## 8. Stretch goals

1. **CDC relay**: replace the polling relay with a logical-decoding based publisher (illustrative, uses a third-party connector or your own consumer of the replication slot). Monitor `pg_replication_slots` and `max_slot_wal_keep_size`; show the disk-fill failure when the connector is down.
2. **Partitioned inbox**: partition the inbox by day (declarative partitioning), drop old partitions, and show the dedup window you choose against your topic retention.
3. **20M orders** run (full path): size the DB and topics first; report throughput and what became the first bottleneck.
4. **Zombie fencing**: add consumer epochs to every effect table and prove with `SIGSTOP`/`SIGCONT` that a frozen consumer cannot write after eviction.
5. **Priority lanes**: premium orders get their own topic and dedicated consumers; measure their p99 during a bulk burst of 5x.
6. **Event-sourced inventory**: record stock movements as an append-only table with `UNIQUE(product_id, seq)` and derive `current_qty`; rebuild it by replay and compare checksums.
7. **Replay drill**: reset the notification group to offset 0 and prove no customer receives a second message.
8. **Schema evolution**: ship `OrderPlaced` v2 with an extra optional field while v1 consumers keep running; add CI-style compatibility checks.
9. **Backpressure at the edge**: return `429` with `Retry-After` when pipeline lag exceeds a threshold and have the submitter honor it; show the SLO impact.

---

## 9. Grading rubric

Score each criterion 0-3 (0 = missing, 1 = basic, 2 = solid, 3 = excellent) and multiply by its weight. The weights sum to 13, so the maximum is 39 points. Passing is 26 with no 0 in Correctness proof or Failure testing.

| Criterion (weight) | 1: basic | 2: solid | 3: excellent |
|---|---|---|---|
| Correctness proof (x3) | Auditor exists but a run passes only without faults | 1M run under chaos passes with all of I1-I9, one seed | Two chaos seeds pass; the auditor has been shown to fail via the negative control; run is non-trivial per A10 |
| Outbox and inbox discipline (x2) | Outbox used for some events; some publishes bypass it | Every event via outbox; every consumer has an inbox in the same transaction as the effect | Plus: per-aggregate ordering handled (key and relay), sequence-gap safe polling or CDC, bounded tables with cleanup |
| Saga and compensation (x2) | Happy path and one compensation | Every failure case compensates; pivot identified; compensations idempotent and retried until success | Plus: reaper and timeouts, semantic lock for PENDING orders, tested in A7 and A9 |
| Retries, DLQ, backpressure (x2) | Fixed retry, DLQ exists | Backoff with jitter, bounded attempts, poison handled, systemic breaker, alerts specified | Plus: retry budget, measured storm avoidance, redrive tool tested, lag-based edge backpressure |
| Performance and SLOs (x1) | SLOs stated | SLOs measured in steady phase; capacity estimate vs measurement within 2x | Bottleneck identified and fixed with before/after numbers; chaos SLOs met |
| Failure testing (x1) | A few faults by hand | Scripted chaos with a fixed seed and replayable log | Faults cover all rows of 3.1 plus a zombie consumer; every failure-table row marked tested or explicitly paper-only |
| Design document (x1) | Template headings present | Numbers derived, trade-offs with measurements, ERD and state machine | Estimates compared with results, honest open questions, ADRs for the three main choices |
| Operability (x1) | Counters exist | Lag, DLQ and outbox-pending dashboards (Grafana or text), correlation ids | A tested runbook; alert thresholds justified from SLOs |
