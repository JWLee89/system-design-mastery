# Module 11 project: one marketplace, two architectures, one contract

Duration: 8-10 sessions of 2-3 hours (the lesson's day plan starts the project on day 8; budget the rest as extra sessions). Language: **any**. The product is specified by an HTTP contract, SQL checks, shell scripts and metrics. You implement it in whatever language and framework you like. Nothing here requires a particular language.

You build the **same product twice**: **A**, a modular monolith, and **B**, three services with separate databases behind a gateway. One black-box contract suite must pass on both. Then you measure what the boundaries cost and buy, and you write down a decision you can defend with numbers and ADRs.

---

## 1. Scenario

A small marketplace has four capabilities: **identity** (users), **catalog** (products and prices), **orders** (carts turned into orders, with a price snapshot) and **billing** (payments through an external payment processor, the PSP). The company has 6 engineers today and plans for 30 in two years. The CTO asks: "monolith or services, and when do we switch?" You will answer with evidence from two builds that behave identically from the outside.

### 1.1 Topology and ports

| Component | Build A (modular monolith) | Build B (three services) |
|---|---|---|
| Public entry (`BASE`) | `http://localhost:8100` (the monolith) | `http://localhost:8200` (gateway; routes by path; no business logic) |
| Identity + catalog | module inside the monolith | service `idcat` on 8201 |
| Orders | module inside the monolith | service `orders` on 8202 |
| Billing | module inside the monolith | service `billing` on 8203 |
| Database | Postgres 5432, database `mkt`, schemas `identity`, `catalog`, `orders`, `billing`, one role per module | Postgres 5432, databases `idcat_db`, `orders_db`, `billing_db`, one role per service |
| PSP stand-in | `sdm backend --port 9400 --name psp`, reached through `sdm proxy --listen :9490 --upstream localhost:9400 --admin :9491` | same |
| Hop proxies (B only) | none | `sdm proxy` on 9291 (orders to idcat, admin 9391) and 9292 (orders to billing, admin 9392); services call each other **only** through these ports |

Start Postgres with `docker compose -f infra/compose/postgres.yml up -d` (database `app` exists; create yours with `CREATE DATABASE`). The PSP is called by billing with `GET $PSP_URL/work?ms=20`; a 2xx means "charge succeeded". All PSP faults are injected on the proxy admin port (`POST :9491/faults`, for example `{"latency_ms":2000}`, `{"blackhole":true}`, cleared with `DELETE :9491/faults`).

### 1.2 The HTTP contract (the same on A and B)

Everything is JSON. IDs are opaque strings with a prefix (`usr_`, `prd_`, `ord_`, `pay_`), time-ordered, never sequential integers. Money is integer minor units plus a `currency` field. Timestamps are RFC 3339 UTC. Errors are `application/problem+json` (RFC 9457) with `type`, `title`, `status`, `detail` and a stable `code`.

| Method and path | Behaviour |
|---|---|
| `GET /health` | 200 `{"status":"ok"}`; does not touch the database (liveness) |
| `GET /ops/version` | 200 `{"impl":"monolith"\|"services","version":"..."}` |
| `POST /users:batchCreate`, `POST /products:batchCreate` | body `{"items":[...]}`, at most 1,000 items (413 above that); 200 with `{"results":[{"index":0,"status":201,"id":"..."}\|{"index":1,"status":409\|422,"code":"..."}]}`; each item is independent (per-item results, partial success). User item: `email`, `username`, `country`; product item: `sku`, `title`, `category`, `price_cents`, `currency`, `stock`. **Unknown fields are ignored** (so `sdm gen` NDJSON rows can be sent as they are). Unique: `email`, `sku`. |
| `POST /users`, `GET /users/{id}` | single create (201 with `Location`) and read |
| `GET /products/{id}` | 200 with `ETag`; `If-None-Match` match gives 304 with no body; 404 problem `product_not_found` |
| `GET /products?page_size=N&page_token=T` | keyset pagination ordered by `id`; `page_size` default 50, max 200 (400 `page_size_too_large` above); response `{"items":[...],"next_page_token":"..."}`; the token is opaque, absent on the last page; a token from another query or a tampered token gives 400 `invalid_page_token` |
| `POST /orders` | body `{"user_id","items":[{"product_id","quantity"}]}`; 201 with `Location: /orders/{id}` and `{"id","user_id","status":"pending_payment","total_cents","currency","lines":[{"product_id","quantity","unit_price_cents"}],"version":1}`; `unit_price_cents` is a **snapshot** taken at creation (a later catalog price change never alters an existing order); 404 `user_not_found` / `product_not_found`; 422 `invalid_quantity` (quantity < 1 or > 100); optional `Idempotency-Key` (same semantics as payments below) |
| `GET /orders/{id}` | 200 with `ETag: "v<version>"`; 404 `order_not_found` |
| `GET /orders?user_id=U&page_size=N&page_token=T` | newest first, keyset on `(created_at, id)`; same pagination rules as products |
| `POST /orders/{id}:cancel` | `pending_payment` to `cancelled` (200); optional `If-Match`, mismatch gives 412; a `paid` order gives 409 `order_not_cancellable` |
| `POST /orders/{id}/payments` | `Idempotency-Key` **required** (428 `idempotency_key_required` if absent); body `{"method":"tok_visa"}`; 201 `{"id":"pay_...","order_id","status":"succeeded","amount_cents"}` and the order becomes `paid` (version incremented) in the same logical step. Same key and same body replays the stored response byte for byte (status 201, header `Idempotent-Replay: true`); same key with a different body gives 422 `idempotency_key_reuse`; same key while the first attempt runs gives 409 `request_in_flight` with `Retry-After: 1`; an order already paid under a different key gives 409 `order_already_paid`; PSP failure or timeout gives 503 `psp_unavailable` with `Retry-After: 2`, and the key is released so a retry executes again |
| Any endpoint | `X-Request-Timeout-Ms` (optional) is a deadline: work is abandoned and 504 `deadline_exceeded` returned when it passes; in B the **remaining** budget is passed on to every internal call. `X-Api-Key` selects the rate-limit bucket (see R12). |

---

## 2. Requirements

Numbered so that tests, ADRs and the rubric can cite them. "Both" means A and B.

### 2.1 Product behaviour (both)

* **R1.** Every endpoint in 1.2 behaves as specified, verified by the contract suite (section 5.1) against `BASE`, with no per-architecture branches in the suite.
* **R2.** Orders store a price snapshot; changing a catalog price afterwards changes `GET /products/{id}` but not an existing order.
* **R3.** Payments are idempotent per the table: under 20 concurrent identical requests exactly one `pay_` row and one PSP call are produced; 19 responses are replays or 409 `request_in_flight`.
* **R4.** Pagination is stable under writes: with 1,000 pre-existing orders for a user and 50 concurrent inserts during the walk, the keyset walk returns no duplicate and no missing pre-existing row. An offset-based variant is **not** acceptable.
* **R5.** Error bodies are problem+json on every 4xx and 5xx, including the gateway and shed responses. No 200 with an error body. No stack traces.
* **R6.** Clients may send unknown request fields (ignored) and must receive unknown response fields without failure; enum values (`status`) are documented as open.

### 2.2 Architecture and boundaries

* **R7 (A).** Each module owns its schema. The role `mod_orders` has `USAGE` and DML only on schema `orders` and cannot `SELECT` from `catalog`, `identity` or `billing` (checked by `accept/boundaries-a.sql`). Modules call each other only through an interface (a function or port) in code, never SQL across schemas. Cross-module references are IDs with **no** foreign keys.
* **R8 (B).** Each service owns its database; the role of one service cannot connect to another's database (checked by `accept/boundaries-b.sql`). Services call each other only through the hop proxies of 1.1. Orders keeps `user_id` and `product_id` as plain IDs.
* **R9 (both).** The two builds share **no domain code**. They may share generated API clients or a schema of the contract, nothing else (a shared "common" library of domain types is the classic distributed-monolith seed).
* **R10 (B).** Rolling deploy of one service with the other two untouched must not produce a client-visible error ratio above 0.1% under the steady load of section 3.1, and the two versions of the deployed service must pass the contract suite when running side by side (50/50 at the gateway).
* **R11 (both).** `deploy.sh <arch> <version>` and `rollback.sh <arch>` exist, are idempotent, and report wall-clock time. Rollback of the latest version completes in under 10 minutes including data that was written in the meantime (state how, in the ADR on schema changes).

### 2.3 Resilience and overload

* **R12 (both).** Overload contract. Per-key rate limit (token bucket, 50 req/s sustained, burst 100) on `X-Api-Key`, answered with 429 `rate_limited` and `Retry-After`; requests without a key share the key `anon` (10,000 req/s, burst 20,000, so that the load profiles of section 3 are never rate limited). Overall overload (in-flight above your concurrency limit) is answered **503 `overloaded` with `Retry-After`**, never by letting latency grow without bound. Shedding must be cheap (rejection before any database access).
* **R13 (both).** PSP latency of 2,000 ms must not degrade `POST /orders` or any read. Payments honor a total deadline of 1,500 ms and return 503 `psp_unavailable` with `Retry-After`. At most 20 payment calls may be in flight to the PSP (bulkhead); the 21st is rejected at once.
* **R14 (both).** After the PSP fails 50% of at least 10 consecutive calls, a breaker opens for 5 s, during which payments fail within 50 ms at p99 without a PSP call; half-open admits at most 2 probes. Slow calls (over 500 ms) count as failures. The 503 returned by an open breaker is documented as retryable only after `Retry-After`.
* **R15 (B).** Retries only at one layer: the gateway never retries; `orders` retries idempotent internal GETs at most once, within the remaining deadline and a 10% budget. `POST` hops are never retried by `orders` except with the same idempotency key.
* **R16 (B).** If `billing` is blackholed, `POST /orders`, `GET /orders/*`, and all catalog and identity endpoints keep their SLOs (R13's twin). If `idcat` is blackholed, reads of existing orders keep working; order creation fails fast with 503 `dependency_unavailable` (it needs the price snapshot) rather than hanging.
* **R17 (both).** Paid-order consistency: an order is `paid` if and only if exactly one succeeded payment exists for it. `GET /ops/reconcile` (both builds; in B it queries orders and billing) returns `{"mismatches":[]}` after every failure scenario once faults are cleared and within 60 s.

### 2.4 Operability

* **R18.** `GET /ops/metrics` (text, Prometheus exposition format) per process with: request count by route and status class, latency histogram by route, in-flight, rejected (shed) count, breaker state, PSP call count. In B, also outbound call counts and latencies per downstream.
* **R19.** Structured logs with a request ID that is generated at the entry (`X-Request-Id`, returned in the response and propagated in B) so one request can be followed across services.
* **R20.** A fitness-function script `accept/fitness.sh` that fails if R7/R8 are violated, if a synchronous call chain deeper than 2 internal hops exists in B (analyze a request ID's logs), or if the contract suite fails.

---

## 3. Load profile

Seed data (seeds fixed so runs are comparable). Quick path first; full path once.

```sh
mkdir -p /tmp/m11p && cd /tmp/m11p
# quick path: 100k users, 20k products. Full path: 1m users, 200k products.
sdm gen users    --count 100k --seed 31 --format ndjson --out users.ndjson
sdm gen products --count 20k  --seed 32 --format ndjson --out products.ndjson
# load through the bulk APIs, 500 items per call (also exercises R1 batchCreate)
split -l 500 -a 4 products.ndjson pbatch.
for f in pbatch.*; do
  jq -s '{items: .}' "$f" | curl -s -o /dev/null -w '%{http_code}\n' \
    -X POST "$BASE/products:batchCreate" -H 'Content-Type: application/json' --data-binary @-
done | sort | uniq -c        # expect only 200
# collect IDs by walking the keyset pagination (also a pagination smoke test)
tok=""; : > product-ids.txt
while :; do
  r=$(curl -s "$BASE/products?page_size=200${tok:+&page_token=$tok}")
  echo "$r" | jq -r '.items[].id' >> product-ids.txt
  tok=$(echo "$r" | jq -r '.next_page_token // empty'); [ -z "$tok" ] && break
done
wc -l product-ids.txt                                  # 20000
```

Users are loaded the same way; then create 50,000 orders by a loop of `POST /orders` over `sdm gen orders --count 50k --users 100000 --user-skew zipf:1.1 --seed 33` (map its `user_id` to your created users by rank; the skew makes some users heavy buyers, which makes the order-history pagination meaningful).

Path files for reads (one path per line; the 90/10 mix is 90% reads at **R_read** and 10% writes at **R_write**):

```sh
# 80% single product, 20% list (as a ratio of lines in the file)
awk 'NR%5!=0 {print "/products/" $1} NR%5==0 {print "/products?page_size=50"}' product-ids.txt > read-paths.txt
printf '{"user_id":"%s","items":[{"product_id":"%s","quantity":2}]}' "$USER1" "$(head -1 product-ids.txt)" > order-body.json
```

### 3.1 Steady state (R_read = 180 rps, R_write = 20 rps)

```sh
# 5 minutes, two generators in parallel; both with a 10 s warm-up excluded
sdm load http --url $BASE --path-file read-paths.txt --rps 180 --duration 5m --warmup 10s \
  --timeout 2s --report json --out reads.jsonl > reads.json &
sdm load http --url $BASE --path-file <(echo /orders) --method POST --body-file order-body.json \
  --header "Content-Type: application/json" \
  --rps 20 --duration 5m --warmup 10s --timeout 2s --report json --out writes.jsonl > writes.json &
wait
```

(No `X-Api-Key` header: the load uses the generous `anon` bucket; only the keys `noisy` and `good` of test P3 meet the 50 req/s limit.) Validity checks for every run: `dropped_client` is 0, `achieved_rps` within 2% of the target, the generator uses well under one core.

### 3.2 Capacity (milestone M3)

Stepped ramp until the knee: `--rps-profile "0s:100,60s:100,61s:200,120s:200,121s:400,180s:400,181s:800,240s:800"` with the read mix, once per architecture. Record the rate at which p99 first exceeds 100 ms and the rate at which `ok_2xx / sent` falls below 99%. Declare `C_read(A)`, `C_read(B)`. Compare with the prediction from Little's law and your measured service time (write the prediction first).

### 3.3 Burst (20x)

Baseline `R_read = 180, R_write = 20`; burst to 20x the **baseline** for 30 s, ramps of 2 s:

```sh
sdm load http --url $BASE --path-file read-paths.txt --duration 100s --timeout 2s \
  --rps-profile "0s:180,20s:180,22s:3600,52s:3600,54s:180,100s:180" --report json --out burst-reads.jsonl > burst.json
```

If your harness saturates at 3,600 rps, state the largest multiple your load host can generate validly (`dropped_client` 0) and use it for both builds; what matters is that A and B see the same profile.

### 3.4 Failure injection (milestone M5)

| ID | Injection | Applies to | Duration |
|---|---|---|---|
| F1 | PSP proxy `latency_ms` 2000 | A, B | 120 s |
| F2 | PSP proxy `blackhole` true | A, B | 120 s |
| F3 | proxy 9392 (orders to billing) `blackhole` true | B | 120 s |
| F4 | proxy 9391 (orders to idcat) `blackhole` true | B | 120 s |
| F5 | every hop proxy `latency_ms` 2, then 10 (hop-cost measurement) | B | 60 s each |

During each failure run the steady-state reads, the 20 rps order writes, **and** 5 rps of payments (a script that creates an order, then pays it with a fresh `Idempotency-Key`). Predictions go in the hypothesis log before the run.

---

## 4. SLOs

Measured at `BASE`, request-based, over the 5-minute test windows of section 5 (a 30-day budget is shown for scale, at 200 rps total).

| SLO | SLI (good / valid) | Target | Budget over 30 days |
|---|---|---|---|
| SLO-R: reads | `GET /products*`, `GET /orders*` answered 2xx or 304 within 100 ms / valid reads (valid: well-formed and within the rate limit) | 99.9% | 180 rps x 2,592,000 s = 466.6M reads; 0.1% = 466,560 bad |
| SLO-W: order create | `POST /orders` answered 201 within 250 ms / valid | 99.5% | 20 rps => 51.84M; 0.5% = 259,200 bad |
| SLO-P: payments | `POST /orders/{id}/payments` answered 201 within 400 ms, or 503 `psp_unavailable` **within 1,500 ms** when the PSP is faulted / valid | 99% (healthy PSP) | 5 rps => 12.96M; 1% = 129,600 bad |
| SLO-S: shedding | during overload, accepted requests meet SLO-R p99 of 500 ms, rejected ones are answered in under 50 ms with `Retry-After`, and **no** 5xx other than 503 is produced | 100% of windows | not a ratio |
| SLO-D: integrity | duplicate payments, paid orders without a succeeded payment (and the converse), lost acknowledged orders | 0 | any occurrence is a postmortem |

Burn-rate thresholds you must use in `docs/alerts.md`: for SLO-R, 14.4x over 1 h is 1.44% errors, 6x over 6 h is 0.6%; for SLO-W, 7.2% and 3.0%.

---

## 5. Acceptance tests

All scripts live in `accept/`, run from the repository root with `BASE` set, exit non-zero on failure, and print one `PASS` or `FAIL` line per check. `accept/run-all.sh` runs everything against one architecture and writes `results/<arch>/summary.json`.

### 5.1 Contract suite (`accept/contract.sh`, runs unchanged on A and B)

```bash
#!/usr/bin/env bash
# accept/contract.sh : black-box contract checks. Usage: BASE=http://localhost:8100 accept/contract.sh
set -u
: "${BASE:?set BASE}"
PSPA=${PSPA:-http://localhost:9491}      # PSP proxy admin
fails=0
ok()   { printf 'PASS %s\n' "$1"; }
bad()  { printf 'FAIL %s\n' "$1"; fails=$((fails+1)); }
check(){ # check "name" expected actual
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (expected '$2', got '$3')"; fi
}
code(){ curl -s -o /dev/null -w '%{http_code}' "$@"; }
J='Content-Type: application/json'
uniq_id(){ date +%s%N | cut -c1-16; }

# C1 users and products
U=$(curl -s -X POST "$BASE/users" -H "$J" -d "{\"email\":\"c$(uniq_id)@x.test\",\"username\":\"c$(uniq_id)\",\"country\":\"KR\"}" | jq -r .id)
case "$U" in usr_*) ok "C1 user id prefix";; *) bad "C1 user id prefix ($U)";; esac
P=$(curl -s -X POST "$BASE/products:batchCreate" -H "$J" \
  -d "{\"items\":[{\"sku\":\"S$(uniq_id)\",\"title\":\"t\",\"category\":\"c\",\"price_cents\":1250,\"currency\":\"USD\",\"stock\":10,\"unknown_field\":1}]}" \
  | jq -r '.results[0].id')
case "$P" in prd_*) ok "C2 batchCreate ignores unknown field";; *) bad "C2 batchCreate ($P)";; esac
check "C3 batch cap" 413 "$(jq -n '{items:[range(1001)|{sku:"x\(.)"}]}' | curl -s -o /dev/null -w '%{http_code}' -X POST "$BASE/products:batchCreate" -H "$J" --data-binary @-)"

# C4 ETag and 304
E=$(curl -sI "$BASE/products/$P" | tr -d '\r' | awk -F': ' 'tolower($1)=="etag"{print $2}')
[ -n "$E" ] && ok "C4 etag present" || bad "C4 etag present"
check "C5 conditional GET" 304 "$(code -H "If-None-Match: $E" "$BASE/products/$P")"

# C6 order, snapshot, problem+json
O=$(curl -s -X POST "$BASE/orders" -H "$J" -d "{\"user_id\":\"$U\",\"items\":[{\"product_id\":\"$P\",\"quantity\":2}]}")
OID=$(echo "$O" | jq -r .id)
check "C6 order total" 2500 "$(echo "$O" | jq -r .total_cents)"
check "C7 order status" pending_payment "$(echo "$O" | jq -r .status)"
check "C8 qty 0 -> 422" 422 "$(code -X POST "$BASE/orders" -H "$J" -d "{\"user_id\":\"$U\",\"items\":[{\"product_id\":\"$P\",\"quantity\":0}]}")"
check "C9 problem content type" "application/problem+json" \
  "$(curl -s -o /dev/null -w '%{content_type}' "$BASE/orders/ord_nope" | cut -d';' -f1)"
check "C10 problem code" order_not_found "$(curl -s "$BASE/orders/ord_nope" | jq -r .code)"

# C11 payments: key required, replay, mismatch
check "C11 key required" 428 "$(code -X POST "$BASE/orders/$OID/payments" -H "$J" -d '{"method":"tok_visa"}')"
K="k-$(uniq_id)"
R1=$(curl -s -X POST "$BASE/orders/$OID/payments" -H "$J" -H "Idempotency-Key: $K" -d '{"method":"tok_visa"}')
R2=$(curl -s -X POST "$BASE/orders/$OID/payments" -H "$J" -H "Idempotency-Key: $K" -d '{"method":"tok_visa"}')
check "C12 payment status" succeeded "$(echo "$R1" | jq -r .status)"
check "C13 replay identical body" "$R1" "$R2"
check "C14 key reuse mismatch" 422 "$(code -X POST "$BASE/orders/$OID/payments" -H "$J" -H "Idempotency-Key: $K" -d '{"method":"tok_amex"}')"
check "C15 order now paid" paid "$(curl -s "$BASE/orders/$OID" | jq -r .status)"
check "C16 cancel paid -> 409" 409 "$(code -X POST "$BASE/orders/$OID:cancel")"

# C17 in-flight conflict: slow PSP (1 s) and two parallel same-key requests
O2=$(curl -s -X POST "$BASE/orders" -H "$J" -d "{\"user_id\":\"$U\",\"items\":[{\"product_id\":\"$P\",\"quantity\":1}]}" | jq -r .id)
curl -s -X POST "$PSPA/faults" -d '{"latency_ms":1000}' >/dev/null
K2="k2-$(uniq_id)"
( code -X POST "$BASE/orders/$O2/payments" -H "$J" -H "Idempotency-Key: $K2" -d '{"method":"tok_visa"}' > /tmp/c17.a ) &
sleep 0.2
S=$(curl -s -D - -o /dev/null -X POST "$BASE/orders/$O2/payments" -H "$J" -H "Idempotency-Key: $K2" -d '{"method":"tok_visa"}' | tr -d '\r')
wait
curl -s -X DELETE "$PSPA/faults" >/dev/null
check "C17 first request 201" 201 "$(cat /tmp/c17.a)"
echo "$S" | head -1 | grep -q ' 409' && ok "C18 in-flight 409" || bad "C18 in-flight 409"
echo "$S" | grep -qi '^retry-after:' && ok "C19 in-flight Retry-After" || bad "C19 in-flight Retry-After"

# C20 keyset pagination: bad token, size cap
check "C20 page_size cap" 400 "$(code "$BASE/products?page_size=1000")"
check "C21 tampered token" 400 "$(code "$BASE/products?page_size=5&page_token=AAAA")"

echo "failures: $fails"; exit $((fails>0))
```

The suite above is the **core**; extend it to cover every row of 1.2 (at least 40 checks in total): `If-Match` 412, tolerant reader on `status`, deadline header (`X-Request-Timeout-Ms: 100` with a 2 s PSP latency returns 504 or 503 within 300 ms), `GET /ops/version`, 404 problems for unknown users and products, 409 `order_already_paid` under a second key, and a concurrent-20 test for R3.

### 5.2 Boundary checks

`accept/boundaries-a.sql` (run with `psql -U postgres mkt -f`), must print only `ok` rows:

```sql
-- R7: module roles cannot read other modules' schemas
SELECT 'orders cannot read catalog' AS check,
       CASE WHEN has_schema_privilege('mod_orders', 'catalog', 'USAGE') THEN 'FAIL' ELSE 'ok' END AS result
UNION ALL
SELECT 'orders cannot read billing',
       CASE WHEN has_schema_privilege('mod_orders', 'billing', 'USAGE') THEN 'FAIL' ELSE 'ok' END
UNION ALL
SELECT 'billing cannot read orders',
       CASE WHEN has_schema_privilege('mod_billing', 'orders', 'USAGE') THEN 'FAIL' ELSE 'ok' END
UNION ALL
-- no cross-schema foreign keys
SELECT 'no cross-schema FK',
       CASE WHEN EXISTS (
         SELECT 1 FROM pg_constraint c
         JOIN pg_class a ON a.oid = c.conrelid
         JOIN pg_class b ON b.oid = c.confrelid
         WHERE c.contype = 'f' AND a.relnamespace <> b.relnamespace
       ) THEN 'FAIL' ELSE 'ok' END;
```

`accept/boundaries-b.sql` (run against the `postgres` database):

```sql
-- R8: a service role cannot connect to another service's database
SELECT 'orders role cannot connect to billing_db' AS check,
       CASE WHEN has_database_privilege('svc_orders', 'billing_db', 'CONNECT') THEN 'FAIL' ELSE 'ok' END AS result
UNION ALL
SELECT 'billing role cannot connect to orders_db',
       CASE WHEN has_database_privilege('svc_billing', 'orders_db', 'CONNECT') THEN 'FAIL' ELSE 'ok' END
UNION ALL
SELECT 'idcat role cannot connect to orders_db',
       CASE WHEN has_database_privilege('svc_idcat', 'orders_db', 'CONNECT') THEN 'FAIL' ELSE 'ok' END;
```

(`has_database_privilege` is true for `PUBLIC` grants: revoke `CONNECT` from `PUBLIC` on each database.)

### 5.3 Performance, resilience and operations tests

| Test | Procedure | Pass when |
|---|---|---|
| P1 Steady SLOs | 3.1 load, one run per architecture | SLO-R, SLO-W, SLO-P met; `dropped_client` 0; `/ops/reconcile` clean |
| P2 Capacity | 3.2 ramp | `C_read` declared; measured knee within a factor of 2 of your Little's-law prediction (otherwise explain in the hypothesis log) |
| P3 Rate-limit fairness | `sdm load http --header "X-Api-Key: noisy" --rps 300 --duration 20s` while `sdm load http --header "X-Api-Key: good" --rps 40 --duration 20s` (both against `GET /products/<id>`) | `noisy`: more than 70% of requests are 429 with `Retry-After`; `good`: 100% 2xx and p99 within 20% of its solo p99 |
| P4 Burst | 3.3 profile | SLO-S holds; `status_counts` contains only 200, 304, 429, 503; p99 of accepted requests under 500 ms during the burst; p99 back under 100 ms within 30 s after the burst |
| P5 Idempotency under failure | script: create 200 orders, for each fire the **same** payment key 3 times, two of them while `sdm proxy` on 9491 has `drop_rate` 0.3 | psql count of `pay_` rows equals the number of orders paid (one per order); no order paid twice; `/ops/reconcile` clean |
| P6 Pagination stability | R4: walk 1,000 orders of one user with 50 concurrent inserts | no duplicate ID, no missing pre-existing ID |
| F1-F4 | section 3.4 with predictions made first | R13 (F1, F2), R14 (F2), R16 (F3, F4), R17 (all) satisfied; breaker metric opened at least once |
| F5 Hop cost | set 2 ms then 10 ms on both hop proxies, run 3.1 | the extra p50 of `POST /orders` and of `POST .../payments` agrees with (hops on the path x added latency) within 30%; table in the report |
| O1 Deploy and rollback | `deploy.sh` a version that changes a response field (additive), under 3.1 load, then `rollback.sh` | error ratio during deploy under 0.1%; times recorded; rollback under 10 minutes |
| O2 Version skew (B) | run old and new `orders` side by side, 50/50 at the gateway | contract suite passes through both; no 5xx |
| O3 Fitness | `accept/fitness.sh` | exit 0 on both |
| O4 Cold read | a person who did not write the code follows `docs/runbook-psp.md` to mitigate F2 | mitigated within 10 minutes using only the runbook |

---

## 6. Milestones

| M | Sessions | Work | Done when |
|---|---|---|---|
| M0 | 1 | Read lesson sections 3-4 and 10. Write ADR-001 (modular monolith or services first) and ADR-002 (data ownership) **before** coding; sketch the contract's OpenAPI or an equivalent table; create the repo layout. | Two ADRs in `adr/` with rejected alternatives; contract table committed. |
| M1 | 1-2 | Build A skeleton: modules, schemas, roles, health, users and products, batchCreate, keyset pagination, ETags. Seed the data (3). | `accept/contract.sh` core checks C1-C5, C20-C21 pass; `boundaries-a.sql` all `ok`. |
| M2 | 1-2 | Finish A: orders, snapshots, payments with idempotency, cancel, deadlines, problem+json everywhere. PSP stand-in and proxy running. | Full contract suite passes on A; P5 and P6 pass on A. |
| M3 | 1 | Baseline measurements on A: steady state, capacity ramp, burst. Write predictions first. | `results/A/` has steady, capacity and burst reports; `C_read(A)` declared; P1 and P2 pass. |
| M4 | 2 | Build B: gateway, `idcat`, `orders`, `billing`, separate databases, hop proxies, internal APIs with deadline propagation. | **The identical** `accept/contract.sh` passes on B without modification; `boundaries-b.sql` all `ok`. |
| M5 | 1-2 | Resilience on both: bulkhead, breaker, deadlines, 429 and 503 contract, shedding (R12-R16). Failure runs F1-F5. | F1-F5 pass for both with the hypothesis log filled in (at least 3 predictions refuted and analyzed); P3, P4 pass on both. |
| M6 | 1 | Operability: metrics, logs, request IDs, reconcile, deploy and rollback scripts, version-skew test, fitness script (R10, R11, R17-R20). | O1-O3 pass; alerts and one runbook written. |
| M7 | 1 | Comparison: run P1, P2, P4 and F1-F5 for both with three repetitions; fill `results/compare.csv`. | CSV and chart-free summary table with spread; every cell backed by a raw file. |
| M8 | 1-2 | Team-scaling model, ADRs 003-006, design document, final decision memo. | Deliverables in section 8 complete; O4 done by a second person (or by you after two days from the runbook alone). |

---

## 7. Stretch goals

* **S1. Strangler.** Start from A only, then extract `billing` from the running monolith using a facade with a percentage split (lab 7) and a database move with `sdm util checksum` verification; keep the contract suite green throughout and measure the migration's error ratio.
* **S2. Outbox and events.** Replace the synchronous `orders` to `billing` payment confirmation in B with an outbox and idempotent consumer; show that R17 holds across a crash between commit and publish.
* **S3. Version header.** Add date-pinned API versions (`Api-Version: 2025-01-01`) with one deliberate change (rename `total_cents` to `amount.total` in a new version), serve both, and prove old clients are unaffected.
* **S4. Webhooks.** Deliver `order.paid` events to a registered URL with HMAC signatures, a timestamp window, at-least-once retry with backoff and jitter, and per-endpoint isolation (a slow receiver must not delay others); test with `sdm backend` as the receiver.
* **S5. Tenant isolation.** Add `X-Tenant` with row-level security on A and database-per-tenant on B for one marked "whale" tenant; run a noisy-neighbor test.
* **S6. Cost model.** Price both builds at 10x the measured load on a cloud of your choice (compute, cross-AZ transfer for B's hops at the measured bytes per request, observability volume) and find the traffic level at which the cost per 1,000 orders of B equals A.
* **S7. Chatty variant.** Make B's order creation call `idcat` once per line item (N+1), measure with 1, 5, 20 lines, then fix it with a batch endpoint; report the hop-count and p99 delta.

---

## 8. Deliverables

1. **Code and configuration** for A and B, `deploy.sh`, `rollback.sh`, a `README` with exact commands to start either build from nothing, and `accept/` with the scripts above.
2. **`results/`**: raw `sdm load` JSON and JSON-lines for every run (three repetitions), `compare.csv` with columns `arch,test,metric,run1,run2,run3,median`, the hypothesis log (`results/hypotheses.md`: prediction, observed, verdict).
3. **ADRs** in `adr/` (at least six, Nygard format: title, status, context with numbers, decision, consequences, **rejected alternatives with reasons**): 001 starting architecture; 002 data ownership and no cross-boundary FKs; 003 pagination and cursor format; 004 idempotency storage and key lifetime; 005 failure policy (timeouts, retry layer, breaker, bulkhead, shedding); 006 rollout and rollback of schema changes. One ADR must be **superseded** by a later one after you measured something (show the process).
4. **Design document**, `design.md`, following `templates/design-doc.md` headings:

   | Heading | Required content for this project |
   |---|---|
   | 1. Summary | both builds, the decision, the headline numbers (p99, capacity, availability under F1-F4, rollback time) |
   | 2. Requirements (2.1 to 2.4) | goals, R1-R20 summarized, SLOs of section 4, non-goals (for example "no multi-region", "no real PSP") |
   | 3. Estimation | request rates by endpoint, Little's-law concurrency per service, serial availability of B's chains (formula and measured), tail amplification for fan-out reads, storage for 100k users and 50k orders, cross-AZ bytes per request |
   | 4. API | the contract of 1.2 in OpenAPI or table form, error catalogue with `code` values, pagination and idempotency semantics, versioning and deprecation policy |
   | 5. Data model (5.1 to 5.3) | access patterns, **two** real ERDs (Mermaid `erDiagram`): A's schemas and B's databases, with IDs-only references marked, schema decisions (snapshot columns, idempotency table, keyset index) |
   | 6. Architecture (6.1, 6.2) | sequence diagrams for `POST /orders` and `POST /orders/{id}/payments` on A and on B, component responsibilities, the seam (port) used for extraction |
   | 7. Trade-offs considered | at least five decisions with alternatives, including build A first versus B first, sync versus async for payment confirmation, shared versus separate databases, gateway logic, REST versus gRPC internally |
   | 8. Failure analysis (8.1 to 8.3) | 8.1 overload behavior (P3, P4 results), 8.2 data and consistency risks (unknown PSP outcome, the key stuck in flight, the order-payment gap in B), 8.3 security and abuse (key reuse across tenants, rate-limit bypass, unbounded `page_size`); a table of F1-F5 predicted versus observed |
   | 9. Capacity plan | `C_read(A)`, `C_read(B)`, N-1 headroom, what happens at 1.5x and 3x, the scaling unit for each architecture |
   | 10. Rollout | deploy order for B, canary and rollback criteria, schema change policy (expand, migrate, contract), how a strangler extraction would proceed |
   | 11. Open questions | at least five real unknowns (for example, PSP duplicate-key semantics, behavior above 1,000 rps on your hardware) |
   | Appendix A. Experiments and measurements | all tables from `compare.csv`, the hypothesis log, F5 hop-cost table |
   | Appendix B. References | lesson sections and papers used |

5. **Team-scaling model** (`docs/team-model.md` or a section of the design doc): for team sizes 3, 6, 12, 30 and 60, estimate for each architecture the coordination cost (pairs of engineers who must agree on a change, deploy queue contention, on-call load per engineer, platform headcount). State every assumption and the team size at which your model says to split. Present a sensitivity check: which assumption flips the answer.
6. **Decision memo** (one page): your recommendation to the CTO for the 6-engineer company and the trigger conditions for revisiting it, each tied to a measured number or a model assumption.
7. **Runbook** `docs/runbook-psp.md` for F2 and **alert rules** `docs/alerts.md` with the burn-rate thresholds of section 4.

---

## 9. Grading rubric

Score each criterion 1 to 4 and multiply by its weight. 1 = missing or only claimed; 2 = works on the happy path or is partially evidenced; 3 = meets the requirements with evidence; 4 = exemplary (evidence, insight beyond the brief, reproducible by someone else). Total 100 points; 70 is a pass; 85 or more is strong.

| Criterion (weight) | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| Contract and same-product proof (10) | suite missing or per-architecture branches | suite passes on one build | one unmodified suite (40+ checks) passes on both | plus tolerant-reader and compatibility checks that actually caught a bug you introduced |
| Boundaries and data ownership (10) | shared tables, FKs across modules | schemas split, but not enforced | roles and database privileges enforced by SQL checks; IDs only | plus a fitness function in CI-style script that fails on a seeded violation |
| API design quality (10) | inconsistent errors, offset paging | cursor paging, mostly consistent errors | keyset with opaque validated tokens, problem+json everywhere, ETags, bulk partial results | plus documented evolution policy shown by a worked non-breaking change |
| Idempotency and consistency (10) | duplicates possible | key table but races | exactly-once effect proven by P5 under drops; reconcile clean | plus crash-recovery of a stuck in-flight key explained and tested |
| Resilience and overload (15) | no timeouts | timeouts only | deadlines, bulkhead, breaker, 429 and 503 contract; F1-F4 pass | plus retry-budget evidence and a refuted prediction analyzed to a design change |
| Measurement rigor (15) | single runs, no predictions | repeated runs, no model | predictions first, three repetitions with spread, validity checks, formula comparison (serial availability, hop cost, Little) | plus a discrepancy investigated to a root cause (profile, trace or counter) |
| Operability and delivery (10) | manual steps | scripts for one build | deploy, rollback, skew test, metrics, request IDs on both | plus a cold-reader runbook success (O4) |
| Decision quality: ADRs and design doc (15) | prose opinions | ADRs without alternatives | six ADRs with numbers and rejected alternatives; design doc complete; ERDs real | plus a superseded ADR driven by data, and a sensitivity analysis of the team model |
| Team-scaling model and memo (5) | assertions | one team size | five team sizes with explicit assumptions | plus an assumption sweep and clear trigger conditions |

Self-assessment shortcut: if `accept/run-all.sh` cannot run from a clean checkout on a machine that has only Docker, `sdm`, `curl`, `jq` and your language toolchain, cap the first criterion at 2.
