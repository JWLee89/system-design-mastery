# Module 06 project: a caching layer for a product-catalog read API

Build, measure and break a caching layer for a product-catalog read API. It must meet latency and hit-ratio SLOs
under a replayed trace containing a flash-sale spike, keep the data fresh within a stated bound, and degrade
gracefully when Redis is down or slow. You write the service in **any language**; everything is specified by HTTP
behaviour, SQL, CLI commands, files and metrics, and graded by the acceptance scripts below plus a design document.

Expect 6 to 8 sessions of 2 to 3 hours. Prerequisites: the module 06 lesson (`README.md`) and at least labs 3, 4, 5 and 10
(`labs.md`); the lab service of `labs.md` section 0.2 is the natural starting point, but you may start over.

## 1. Scenario

You are the owner of the read path of the catalog service at a mid-size marketplace. Product pages, search results
and the mobile app all call `GET /v1/products/{id}`. Last quarter, a flash sale on a few dozen SKUs took the
database to 100% CPU and the site returned 503s for six minutes; a Redis restart two weeks later did the same.
Product management has agreed to these terms: **prices and stock may be up to 5 minutes (300 s) stale in the worst case
(every invalidation lost), and typically less than 2 seconds stale after an update**; availability of the read path
matters more than freshness during incidents. You must deliver a caching layer that survives both events.

Constraints that shape the design (and are part of the test bed, not negotiable):

* The system of record is **Postgres 16** (`infra/compose/postgres.yml`), table `products` (see 3.2). Between your
  service and Postgres sits a fault-injecting hop (`sdm proxy`) adding 5 ms of latency, and your service may hold
  **at most 16 database connections**. This constructs a database whose ceiling `D` (point reads per second) is
  low enough that the cache is load-bearing; you measure `D` in milestone M1.
* The cache is **Redis 7** (`infra/compose/redis.yml`), reached through a second `sdm proxy` so that "Redis down"
  and "Redis slow" can be injected without touching Docker.
* The service is stateless and horizontally scalable: your design must be correct with more than one instance
  (the acceptance suite runs two).

```mermaid
flowchart LR
    LG[sdm load] --> S1[catalog service #1<br/>:8090]
    LG --> S2[catalog service #2<br/>:8091]
    S1 --> L1a[(L1 in-process)]
    S2 --> L1b[(L1 in-process)]
    S1 -->|:6390| RP[sdm proxy<br/>admin :6391]
    S2 -->|:6390| RP
    RP --> R[(Redis 7<br/>:6379)]
    S1 -->|:5440, 16 conns max| DP[sdm proxy +5 ms<br/>admin :5441]
    S2 -->|:5440| DP
    DP --> PG[(Postgres 16<br/>:5432)]
```

## 2. Environment and data

```sh
( cd tools && cargo build --release ); export PATH="$PWD/tools/target/release:$PATH"
export W=/tmp/sdm-m06-project && mkdir -p "$W"
docker compose -f infra/compose/postgres.yml up -d
docker compose -f infra/compose/redis.yml up -d redis
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done

# the database hop (+5 ms), and the Redis hop (no fault by default)
sdm proxy --listen :5440 --upstream 127.0.0.1:5432 --admin :5441 &
sdm proxy --listen :6390 --upstream 127.0.0.1:6379 --admin :6391 &
curl -s -X POST localhost:5441/faults -d '{"latency_ms":5}'
```

Standard scale is **1,000,000 products** (data volume quick path). The scale-up variant (stretch) is 10,000,000
products (full path, about 2.5 GB of table plus indexes). Data and traces, all seeded so results are comparable:

```sh
# schema and data: the products table from labs.md 0.1 (id, sku, title, category, price_cents, currency, stock, created_at, version)
sdm gen products --count 1m --seed 6000 --no-header \
 | docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 \
     -c "COPY products (id,sku,title,category,price_cents,currency,stock,created_at) FROM STDIN WITH (FORMAT csv)"

# baseline traffic: zipf 1.0 over the catalog (3M paths; the load generator picks uniformly from the file)
keys2paths() { awk -F, -v off="${OFFSET:-0}" '{k=$3; gsub(/[^0-9]/,"",k); print "/v1/products/" (k+off)}'; }
sdm gen keys --count 3m --seed 6001 --keyspace 1m --dist zipf:1.0 --read-ratio 1.0 --no-header | OFFSET=1 keys2paths > $W/baseline-paths.txt

# flash sale: 40 SKUs drawn from ids 600,001-1,000,000 (cold, not in the zipf head) take 98% of the flash traffic
sdm gen keys --count 400k --seed 6002 --keyspace 400k --dist hotset:0.0001:0.98 --read-ratio 1.0 --no-header | OFFSET=600001 keys2paths > $W/flash-paths.txt

# price edits during the sale, and background write noise
seq 600001 600040 | sed 's#^#/v1/products/#' > $W/flash-put-paths.txt
echo '{"price_cents": 4999}' > $W/put.json

# random-id attack and a malformed-id file for the penetration tests
awk 'BEGIN{srand(6003); for(i=0;i<500000;i++) print "/v1/products/" int(10000000+rand()*10000000)}' > $W/attack-paths.txt
printf '/v1/products/-1\n/v1/products/0\n/v1/products/abc\n/v1/products/9999999999999999999999\n' > $W/malformed-paths.txt
```

Check the id range of `baseline-paths.txt` and `flash-paths.txt` as in labs 0.3 (the `OFFSET` must make the smallest
key id a valid product id). After generation, verify the flash set really is cold:
`grep -c -E '/v1/products/6000(0[1-9]|[1-3][0-9]|40)$' $W/baseline-paths.txt` should be a very small fraction of 3M.

**Scale factor F.** All request rates below are for a machine that can sustain the stated load. If in M5 the load
generator reports `dropped_client > 0` or `achieved_rps` below 98% of offered at baseline, pick one scale factor
`F` in (0, 1] and multiply **every rate** by it (record `F` in the design doc). Latency and ratio SLOs are not scaled.

## 3. Requirements

### 3.1 HTTP API (language-agnostic contract)

The service listens on `PORT` (8090; the second instance 8091) and is configured by environment variables:
`PORT`, `REDIS_ADDR`, `PG_DSN` (must set `application_name=catalog-cache` so the tests can count your connections),
`ADMIN` (`1` enables the test hooks of R-26).

| Endpoint | Behaviour |
|---|---|
| `GET /v1/products/{id}` | `200` with `{"id","sku","title","category","price_cents","currency","stock","version"}` and headers `ETag: "v<version>"`, `Cache-Control: public, max-age=5`, `X-Cache: hit_l1\|hit_l2\|miss\|stale\|negative`. `If-None-Match` matching the current ETag returns `304` with no body. Unknown id: `404 {"error":"not_found"}`. Malformed id (not a positive 63-bit integer): `400`. Data source failure with nothing to serve: `503` with `Retry-After: 1` (never `404`). |
| `PUT /v1/products/{id}` | Body `{"price_cents": N}` and/or `{"stock": N}`, parsed as JSON whatever `Content-Type` the client sends (the `curl -d` default is form-encoded). Updates the row and increments `version` in one statement; invalidates the cache after commit; `200` with the new document (and `ETag`); `404` if no row. Succeeds if the **database** commit succeeded even if invalidation failed. |
| `GET /healthz` | `200` while the process is alive, regardless of Redis or Postgres state. |
| `GET /metrics` | Prometheus text format with at least the series of R-24. |

### 3.2 Data model

```sql
CREATE TABLE products (
  id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category text NOT NULL,
  price_cents bigint NOT NULL, currency text NOT NULL, stock integer NOT NULL,
  created_at timestamptz NOT NULL, version bigint NOT NULL DEFAULT 1);
```

Cache keys: Redis `product:{id}` (type free); you may add more keys (tombstones, locks, a namespace version).

### 3.3 Numbered, testable requirements

**Correctness of the read and write path**

* **R-1.** Status codes and bodies per 3.1, including `400`, `404`, `304` (acceptance A1).
* **R-2.** `X-Cache` reports the path that served the response (acceptance A2).
* **R-3.** Every positive cache entry in Redis has a TTL drawn uniformly from 240-300 s (jitter of up to -20%, so the
  maximum is exactly the staleness bound); no key in Redis lacks a TTL (A3).
* **R-4.** A value served from Redis is never more than 300 s older than the database, even if every invalidation
  message is lost (hard bound = the maximum Redis TTL; A6). The only exception is R-17 (stale serving during a Redis outage).

**Consistency**

* **R-5.** After a `PUT` returns, 99.9% of subsequent `GET`s begin to return the new version within 2 s, measured
  by the A5 poller, across both instances (L1 staleness included).
* **R-6.** The interleavings of races A, B and C of README 8.5 produce **0 stale entries in 200 trials each** when the
  test hooks of R-26 widen the race windows (A5).
* **R-7.** A lost invalidation (Redis unreachable during a `PUT`) is bounded by the TTL and counted in
  `invalidation_failures_total` (A6).

**Stampede, penetration, hot keys**

* **R-8.** For a cold key hit by 200 concurrent requests on one instance, the origin receives at most 1 query (A4).
  Across two instances, at most 2.
* **R-9.** During the flash window (190-310 s) the origin request rate (average of `origin_requests_total` over the window) is at most 1.4x the average over 60-180 s: the 40 flash SKUs must not generate repeated loads (A8).
* **R-10.** In the flash window, requests for already-cached SKUs never wait for the database when an entry reaches its soft
  expiry (serve-stale-while-revalidate or probabilistic early refresh); verified by the flash-stream p99 in S-2.
* **R-11.** `404`s are cached for 30 s; transient failures (timeout, connection error) are **never** cached (A7).
* **R-12.** Ids outside `[1, 9223372036854775807]` are rejected with `400` before any cache or DB access. Under
  500 rps of random nonexistent ids (A7) at most 5% of those requests reach Postgres.
* **R-13.** An in-process L1 of at most 50,000 entries with a TTL of at most 2 s absorbs the hottest keys. Staleness
  allowed by L1 is part of the 2 s bound in R-5.

**Degradation (these are the failure drills of section 7)**

* **R-14.** Every Redis call has a timeout of at most 30 ms.
* **R-15.** A circuit breaker around Redis opens after at most 5 consecutive failures and probes again within 5 s.
* **R-16.** At most 16 database queries are in flight per instance (the connection pool and an explicit limit);
  excess misses are shed with `503` + `Retry-After: 1`, answered within 10 ms.
* **R-17.** When Redis is unreachable, the service serves **stale L1 entries up to 120 s old** rather than failing,
  marked `X-Cache: stale`.
* **R-18.** `GET /healthz` stays `200` throughout all drills (a failing dependency must not make the orchestrator
  restart every instance).
* **R-19.** When Redis returns empty (after a flush), the DB never receives more than `D` queries per second and the
  service recovers without manual action (no metastable state, A9).

**Capacity and operations**

* **R-20.** Redis is configured `maxmemory` (never `noeviction`) with an `allkeys-*` policy chosen from a simulation
  you ran (`sdm sim cache`) and justified in the design doc.
* **R-21.** No Redis key without a TTL, no value above 4 KB, no use of `KEYS`; `SCAN` only in test scripts.
* **R-22.** Cold start: after a restart of one instance, the DB never exceeds its ceiling (L1 is empty, Redis is warm).
* **R-23.** Bulk loads and warm-up use jittered TTLs.
* **R-24.** `/metrics` exposes: `cache_requests_total{result=hit_l1|hit_l2|miss|stale|negative|shed|error}`;
  `origin_requests_total`; `origin_inflight`; `cache_errors_total{kind=timeout|conn}`; `breaker_state`;
  `invalidation_failures_total`; and a latency histogram `http_request_duration_seconds{x_cache}`.
* **R-25.** Every number in the design doc cites the command and seed that produced it (the Appendix table).
* **R-26.** (Test hooks, enabled only when `ADMIN=1`.) `POST /__admin/config` with the keys `fill_delay_ms`, `write_delay_ms`,
  `invalidate`, `loader_timeout_ms`, `cache_timeout_ms`, `breaker`, `l1_entries`, `l1_ttl_ms` as defined in `labs.md` 0.2.

## 4. Load profile and SLOs

### 4.1 The replayed trace (600 s)

| Time | Baseline stream (zipf 1.0, 1M products) | Flash stream (40 cold SKUs) | Writes |
|---|---|---|---|
| 0-60 s | 2,000 rps; warm-up, excluded from statistics | idle (1 rps) | 20 rps `PUT` on baseline ids |
| 60-180 s | 2,000 rps | idle | same |
| 180-190 s | 2,000 rps | ramp 1 -> 6,000 rps | same |
| 190-310 s | 2,000 rps | 6,000 rps (peak total 8,000 rps) | same + 5 rps `PUT` on the 40 flash SKUs from t = 200 s to 320 s |
| 310-320 s | 2,000 rps | ramp 6,000 -> 1 rps | same |
| 320-600 s | 2,000 rps | idle | same |

```sh
URL=http://localhost:8090      # one instance; the second instance (8091) is used by A4, A5 and the restart drill
F=${F:-1}; sc() { awk -v f="$F" -v x="$1" 'BEGIN{printf "%d", x*f}'; }
sdm load http --url $URL --path-file $W/baseline-paths.txt --rps $(sc 2000) --duration 600s --warmup 60s \
  --timeout 1s --concurrency 512 --interval 5s --report json --out $W/base.report.json &
sdm load http --url $URL --path-file $W/flash-paths.txt --rps-profile "0s:1,180s:1,190s:$(sc 6000),310s:$(sc 6000),320s:1,600s:1" \
  --duration 600s --timeout 1s --concurrency 512 --report json --out $W/flash.report.json &
sdm load http --url $URL --method PUT --body-file $W/put.json --header "Content-Type: application/json" \
  --path-file $W/baseline-paths.txt --rps 20 --duration 600s --report json --out $W/noise.report.json &
( sleep 200; sdm load http --url $URL --method PUT --body-file $W/put.json --header "Content-Type: application/json" \
  --path-file $W/flash-put-paths.txt --rps 5 --duration 120s --report json --out $W/flashput.report.json ) &
wait
```

Warm-up policy is yours: you may preload Redis from the DB before the run (R-23 applies) or rely on the first
60 s. Document the choice and its cost.

### 4.2 Service level objectives (all measured by the scripts of section 6)

| # | SLO | Target | Source |
|---|---|---|---|
| S-1 | Baseline stream latency over the whole run, flash overlay included | p50 <= 5 ms, **p99 <= 40 ms**, p999 <= 150 ms | `base.report.json` |
| S-2 | Flash stream at its 6,000 rps peak | **p99 <= 30 ms** | `flash.report.json` |
| S-3 | Error rate (non-2xx, non-304, non-404, plus client errors/timeouts), steady state | <= 0.1% in both streams | both reports |
| S-4 | Hit ratio `(hit_l1 + hit_l2 + stale + negative) / all` | **>= 70%** in 60-180 s (cold start); **>= 88%** in 190-310 s; **>= 74%** in 400-600 s (steady state) | `/metrics` samples |
| S-5 | Origin protection | peak concurrent DB queries per instance <= 16; origin request rate (5 s average) <= 75% of `D` at all times in the trace | `pg_stat_activity` sampler, `origin_requests_total` |
| S-6 | Freshness | R-5 (99.9% within 2 s), R-4 (300 s hard bound) | A5, A6 |
| S-7 | Redis down 60 s at 2,000 rps | 2xx >= 95%, **p99 <= 150 ms**, no DB query beyond 16 in flight, `healthz` 200; recovery: p99 <= 40 ms within 30 s of restoration | drill D1 |
| S-8 | Redis slow (+200 ms) 60 s | same as S-7 after a 5 s breaker-open allowance | drill D2 |
| S-9 | Redis returns empty (flush while down) | 2xx >= 95%, origin rate never above `D`, p99 <= 150 ms; full recovery without intervention | drill D3 |

**Why the hit-ratio targets are modest, and what they teach.** With 1M products at zipf 1.0 and 2,000 rps, most
of the catalog is read too rarely for a 300 s TTL to help: a key of rank i is read `2000 / (14.39 i)` times per second, so
only keys of rank below about 40,000 see more than one read per TTL. Computed from the Zipf probabilities with an
**unbounded** cache: steady-state hit ratio `sum_i p_i x r_i T / (1 + r_i T)` is 76.9% for the mean TTL of 270 s (92.4% for a
3,600 s TTL; 99.4% for 86,400 s), and a cold start reaches only 75.1% over the window 60-180 s. A perfect static cache of
200,000 entries would give 88.8%, but that ignores TTL expiry. So 70-74% is "within a few points of the physical
bound" for a 300 s staleness limit, **no Redis size can fix it**, and the design doc must say which lever would raise
it (longer TTL with event-driven invalidation, refresh-ahead, or more traffic per key: see stretch goal 9). The flash window is
higher because 75% of the traffic is on 40 keys. Redis capacity still matters: the whole catalog is about 600 MB at roughly 600 B per
entry, so raise `maxmemory` above the compose default of 256 MB (`config set maxmemory 1gb`) and justify the number.

## 5. Milestones

| # | Session goal | Done when |
|---|---|---|
| M0 | Design-doc skeleton: Requirements and Estimation filled. Estimation includes hit-ratio curve for 1M products (`sdm sim cache`, labs 2), Redis memory for 1M x measured document size, miss stream and `D` at the target hit ratio, p99 mixture math for S-1. | `design.md` sections 2-3 reviewed against the rubric; every number has a formula or a command with a seed. |
| M1 | Service skeleton, direct to Postgres (no cache): API, 400/404/503, `/healthz`, `/metrics` skeleton, 16-connection pool, `application_name`. Measure `D` with a ladder (`sdm load http --rps` 200, 400, ... 2,000; the rate at which p99 crosses 100 ms or errors appear). | A1 passes in `mode=nocache`; `D` recorded (expected roughly 800-2,600 rps with the 5 ms hop; if below 800, lower the hop latency to 3 ms and re-measure). |
| M2 | Cache-aside with Redis: keys, jittered TTL, `X-Cache`, metrics, timeouts, negative caching, id validation. | A1, A2, A3, A7 pass; hit ratio over a 2-minute baseline run reported, and compared with the cold-start bound of 75.1% (section 4.2). |
| M3 | Stampede and hot-key protection: singleflight, soft/hard TTL with serve-stale (or XFetch), bounded origin concurrency and shedding, L1. | A4 passes; the flash stream alone (6,000 rps, 40 cold SKUs) meets S-2 against a cold Redis. |
| M4 | Consistency: versioned fill with tombstones (or leases), invalidation after commit, TTL bound, test hooks. | A5 and A6 pass: 0/200 stale in each race, R-5 poller result recorded. |
| M5 | Full replay (section 4.1) against instance 1 (instance 2 running); tune until S-1 to S-5 hold; capacity plan with measured numbers. | `accept/a08-load.sh` prints PASS for S-1 to S-5 three runs in a row; the failure of one run is explained in the log. |
| M6 | Degradation: Redis timeout, breaker, stale-serve, DB limiter, cold return. Drills D1, D2, D3 executed and recorded. | S-7, S-8, S-9 PASS; `healthz` stayed 200; timelines of `breaker_state`, `origin_inflight` and per-5-s p99 saved under `results/`. |
| M7 | Close out: finish `design.md` (all sections), runbook, postmortem for the worst drill, ADRs, rubric self-assessment. | All deliverables of section 8 present; self-assessed rubric score with evidence links. |

## 6. Acceptance tests

Put these (or your own equivalents) in `accept/`. Each prints `PASS` or `FAIL <reason>` and exits non-zero on failure.
They use the helpers below; all of them only touch HTTP, SQL, Redis commands and `sdm`.

```sh
# accept/lib.sh
URL=${URL:-http://localhost:8090}
psqlx() { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
rcli()  { docker compose -f infra/compose/redis.yml exec -T redis redis-cli "$@"; }
metric(){ curl -s "${2:-$URL}/metrics" | awk -v m="$1" '$1==m {print $2}'; }
cfg()   { curl -s -X POST "${2:-$URL}/__admin/config" -d "$1" >/dev/null; }
fail()  { echo "FAIL $*"; exit 1; }
pass()  { echo "PASS $*"; }
xcache(){ curl -s -o /dev/null -D - "$URL$1" | tr -d '\r' | awk -F': ' 'tolower($1)=="x-cache"{print $2}'; }
```

**A1: API contract** (`a01-api.sh`)

```sh
. accept/lib.sh
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
[ "$(code $URL/v1/products/1)" = 200 ]        || fail "GET 1 not 200"
[ "$(code $URL/v1/products/99999999)" = 404 ] || fail "unknown id not 404"
for p in 0 -1 abc 9999999999999999999999; do [ "$(code $URL/v1/products/$p)" = 400 ] || fail "id $p not 400"; done
curl -s $URL/v1/products/1 | jq -e '.id==1 and (.version|type=="number") and has("price_cents") and has("sku")' >/dev/null || fail "body shape"
etag=$(curl -s -D - -o /dev/null $URL/v1/products/1 | tr -d '\r' | awk -F': ' 'tolower($1)=="etag"{print $2}')
[ -n "$etag" ] || fail "no ETag"
[ "$(code -H "If-None-Match: $etag" $URL/v1/products/1)" = 304 ] || fail "no 304"
[ "$(code $URL/healthz)" = 200 ] || fail "healthz"
pass A1
```

**A2: `X-Cache` and the hit path** (`a02-xcache.sh`)

```sh
. accept/lib.sh
rcli flushall >/dev/null; cfg '{"l1_entries":0}'
[ "$(xcache /v1/products/77)" = miss ]   || fail "first read not miss"
[ "$(xcache /v1/products/77)" = hit_l2 ] || fail "second read not hit_l2"
cfg '{"l1_entries":50000,"l1_ttl_ms":2000}'
xcache /v1/products/77 >/dev/null
[ "$(xcache /v1/products/77)" = hit_l1 ] || fail "L1 not used"
pass A2
```

**A3: TTL and jitter** (`a03-ttl.sh`)

```sh
. accept/lib.sh
rcli flushall >/dev/null; cfg '{"l1_entries":0}'
seq 1 500 | while read i; do curl -s -o /dev/null $URL/v1/products/$i; done
for i in $(seq 1 500); do rcli ttl product:$i; done | awk '
  $1<0 {bad++} {if(min==""||$1<min)min=$1; if($1>max)max=$1; seen[$1]=1}
  END{n=0; for(k in seen)n++; if(bad){print "FAIL key without TTL: " bad; exit 1}
      if(min<235||max>300){print "FAIL ttl range " min "-" max; exit 1}   # drawn from 240..300, minus a few elapsed seconds
      if(n<10){print "FAIL no jitter, distinct ttls=" n; exit 1} print "PASS A3 ttl " min "-" max " distinct=" n}'
rcli --scan --pattern '*' | while read k; do [ "$(rcli ttl "$k")" -ne -1 ] || { echo "FAIL key without TTL: $k"; exit 1; }; done || exit 1
```
(Right after the load the TTLs are 240-300 minus the few seconds elapsed; the script allows 5 s. The awk block is the jitter evidence
and the bound check; the final loop enforces R-21: `ttl` returns -1 for a key without expiry.)

**A4: stampede, one instance and two** (`a04-stampede.sh`)

```sh
. accept/lib.sh
rcli flushall >/dev/null; cfg '{"l1_entries":0}'
b=$(metric origin_requests_total)
seq 1 200 | xargs -P 200 -I{} curl -s -o /dev/null $URL/v1/products/424242
a=$(metric origin_requests_total)
[ $((a-b)) -le 1 ] || fail "origin saw $((a-b)) loads for one cold key (instance 1)"
# two instances (the second on :8091), 200 requests each against the same cold key, concurrently
rcli flushall >/dev/null
b1=$(metric origin_requests_total); b2=$(metric origin_requests_total http://localhost:8091)
( seq 1 200 | xargs -P 200 -I{} curl -s -o /dev/null $URL/v1/products/424243 ) &
( seq 1 200 | xargs -P 200 -I{} curl -s -o /dev/null http://localhost:8091/v1/products/424243 ) &
wait
a1=$(metric origin_requests_total); a2=$(metric origin_requests_total http://localhost:8091)
[ $(( (a1-b1) + (a2-b2) )) -le 2 ] || fail "two instances produced $(( (a1-b1) + (a2-b2) )) loads"
pass A4
```

**A5: consistency races and freshness** (`a05-consistency.sh`)

```sh
. accept/lib.sh
race_b() { id=$1
  cfg '{"fill_delay_ms":300,"write_delay_ms":0}'; rcli del product:$id >/dev/null
  curl -s -o /dev/null $URL/v1/products/$id &
  sleep 0.1
  curl -s -o /dev/null -X PUT $URL/v1/products/$id -d "{\"price_cents\": $((200000+id))}"
  wait; sleep 0.1
  [ "$(curl -s $URL/v1/products/$id | jq .price_cents)" = "$(psqlx -tA -c "SELECT price_cents FROM products WHERE id=$id")" ]; }
cfg '{"invalidate":"versioned","l1_entries":0}'
bad=0; for id in $(seq 1 200); do race_b $id || bad=$((bad+1)); done
[ $bad -eq 0 ] || fail "race B: $bad/200 stale"
# race A (delete_before_write window) and race C (4 concurrent writers) are the same pattern with
# write_delay_ms=200 / 20 and are required too: add race_a and race_c functions as in labs.md Lab 5.
# freshness poller: after each PUT, poll both instances every 20 ms until the new version appears
cfg '{"fill_delay_ms":0,"write_delay_ms":0,"l1_entries":50000,"l1_ttl_ms":2000}'
cfg '{"fill_delay_ms":0,"write_delay_ms":0,"l1_entries":50000,"l1_ttl_ms":2000}' http://localhost:8091
slow=0; for i in $(seq 1 1000); do
  id=$((1000 + i % 200)); v=$(curl -s -X PUT $URL/v1/products/$id -d "{\"price_cents\": $i}" | jq .version)
  t0=$(date +%s%N)
  while [ "$(curl -s http://localhost:8091/v1/products/$id | jq .version)" -lt "$v" ]; do sleep 0.02
    [ $(( ($(date +%s%N)-t0)/1000000 )) -lt 2000 ] || { slow=$((slow+1)); break; }; done
done
[ $slow -le 1 ] || fail "$slow/1000 updates took more than 2 s to be visible on instance 2 (R-5 allows 1)"
pass A5
```

**A6: lost invalidation is bounded** (`a06-lost-invalidation.sh`)

```sh
. accept/lib.sh
cfg '{"invalidate":"versioned","l1_entries":0}'; curl -s -o /dev/null $URL/v1/products/9
b=$(metric invalidation_failures_total)
curl -s -X POST localhost:6391/faults -d '{"refuse":true}' >/dev/null
code=$(curl -s -o /dev/null -w '%{http_code}' -X PUT $URL/v1/products/9 -d '{"price_cents": 424242}')
curl -s -X DELETE localhost:6391/faults >/dev/null
[ "$code" = 200 ] || fail "PUT must succeed when only the invalidation fails (got $code)"
[ "$(( $(metric invalidation_failures_total) - b ))" -ge 1 ] || fail "invalidation failure not counted"
ttl=$(rcli ttl product:9); [ "$ttl" -ge 1 ] && [ "$ttl" -le 300 ] || fail "entry TTL $ttl outside 1..300 (R-3/R-4)"
# the entry may be stale, but only until its TTL: no more than 300 s (R-4).
# For a quick run, lower the TTL range with your own test hook and confirm the entry disappears on time.
pass A6
```

**A7: negative caching, errors, penetration** (`a07-penetration.sh`)

```sh
. accept/lib.sh
rcli flushall >/dev/null; psqlx -c "SELECT pg_stat_statements_reset()" >/dev/null
[ "$(xcache /v1/products/50000000)" != negative ] || fail "first 404 cannot be negative-cached"
[ "$(xcache /v1/products/50000000)" = negative ]  || fail "second 404 not served from negative cache"
# transient failure is not cached as 404:
docker compose -f infra/compose/postgres.yml stop postgres >/dev/null
rcli flushall >/dev/null
code=$(curl -s -o /dev/null -w '%{http_code}' $URL/v1/products/5); [ "$code" = 503 ] || fail "DB down gave $code, want 503"
docker compose -f infra/compose/postgres.yml start postgres >/dev/null; sdm util wait-http $URL/healthz --timeout 30s
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app >/dev/null; do sleep 1; done
sleep 2; code=$(curl -s -o /dev/null -w '%{http_code}' $URL/v1/products/5); [ "$code" = 200 ] || fail "error was cached (got $code after recovery)"
# attack: 500 rps of random nonexistent ids for 30 s, at most 5% reach Postgres
psqlx -c "SELECT pg_stat_statements_reset()" >/dev/null
sdm load http --url $URL --path-file $W/attack-paths.txt --rps 500 --duration 30s --report json --out $W/attack.json
sent=$(jq -s 'last|.sent' $W/attack.json)
calls=$(psqlx -tA -c "SELECT coalesce(sum(calls),0) FROM pg_stat_statements WHERE query ILIKE '%FROM products%' AND query ILIKE '%id%'")
awk -v s=$sent -v c=$calls 'BEGIN{ if (c > 0.05*s) {print "FAIL attack reached DB: " c "/" s; exit 1} print "PASS A7 db_calls=" c " of " s}'
sdm load http --url $URL --path-file $W/malformed-paths.txt --rps 50 --duration 5s --report json --out $W/malformed.json
jq -s -e 'last|.status_counts|keys==["400"]' $W/malformed.json >/dev/null || fail "malformed ids must all be 400"
```

(Postgres restarts take a few seconds and a `docker compose stop` drops connections: your pool must reconnect. That is part of the test.)

**A8: full replay and SLO check** (`a08-load.sh`)

```sh
. accept/lib.sh
F=${F:-1}; rcli flushall >/dev/null; cfg '{"l1_entries":50000,"l1_ttl_ms":2000}'
( while :; do echo "$(date +%s) $(metric 'cache_requests_total{result="hit_l1"}') $(metric 'cache_requests_total{result="hit_l2"}') $(metric 'cache_requests_total{result="stale"}') $(metric 'cache_requests_total{result="negative"}') $(metric 'cache_requests_total{result="miss"}') $(metric 'cache_requests_total{result="shed"}') $(metric origin_requests_total)"; sleep 5; done > $W/counters.txt ) & SAMP=$!
( while :; do psqlx -tA -c "SELECT count(*) FROM pg_stat_activity WHERE application_name='catalog-cache' AND state='active'"; sleep 0.2; done > $W/dbconc.txt ) & CONC=$!
START=$(date +%s)
# ... the four sdm load commands of section 4.1 here, then `wait` on them (not on the samplers) ...
kill $SAMP $CONC
jq -s -e 'last|.latency_ms.p99 <= 40 and .latency_ms.p50 <= 5 and .latency_ms.p999 <= 150' $W/base.report.json >/dev/null || fail "S-1"
jq -s -e 'last|.latency_ms.p99 <= 30' $W/flash.report.json >/dev/null                                   || fail "S-2"
for f in base flash; do jq -s -e 'last|((.sent-.ok_2xx-(.status_counts["304"]//0)-(.status_counts["404"]//0))/(.sent)) <= 0.001' $W/$f.report.json >/dev/null || fail "S-3 $f"; done
hit() { awk -v a=$(( START + $1 )) -v b=$(( START + $2 )) '$1>=a && $1<=b {if(!f){f=1; for(i=2;i<=NF;i++)s[i]=$i} for(i=2;i<=NF;i++)e[i]=$i}
  END{h=(e[2]-s[2])+(e[3]-s[3])+(e[4]-s[4])+(e[5]-s[5]); t=h+(e[6]-s[6])+(e[7]-s[7]); printf "%.4f", h/t}' $W/counters.txt; }
awk -v h=$(hit 60 180)  'BEGIN{exit !(h>=0.70)}' || fail "S-4 cold-start hit ratio $(hit 60 180)"
awk -v h=$(hit 190 310) 'BEGIN{exit !(h>=0.88)}' || fail "S-4 flash hit ratio $(hit 190 310)"
awk -v h=$(hit 400 600) 'BEGIN{exit !(h>=0.74)}' || fail "S-4 steady hit ratio $(hit 400 600)"
[ "$(sort -n $W/dbconc.txt | tail -1)" -le 16 ] || fail "S-5 more than 16 DB queries in flight on one instance"
orate() { awk -v a=$(( START + $1 )) -v b=$(( START + $2 )) '$1>=a && $1<=b {if(!f){f=1; s=$8; ts=$1} e=$8; te=$1} END{printf "%.2f", (e-s)/(te-ts)}' $W/counters.txt; }
awk -v f=$(orate 190 310) -v b=$(orate 60 180) -v d=${D:?set D to the measured ceiling} \
  'BEGIN{ if (f > 1.4*b) {print "FAIL R-9 origin rate in flash " f " vs baseline " b; exit 1} if (f > 0.75*d) {print "FAIL S-5 origin rate " f " > 75% of D"; exit 1} }' || exit 1
pass A8
```

`sent - ok_2xx` counts every non-2xx response; the script subtracts `304` and `404`, which are legitimate. Adjust the field names
if your `sdm load` report nests them differently (see `tools/CONTRACT.md`, "Report fields"). In the sampler above,
the `shed` counts as a request but not as a hit, and the denominator is `hits + miss + shed`.

**A9 to A11: the failure drills** (described fully in section 7; scripts `a09-redis-down.sh`, `a10-redis-slow.sh`, `a11-cold-return.sh` automate them with the same
structure: warm up for 90 s, inject the fault, run the measured window, clear, run the recovery window, evaluate S-7, S-8, S-9 with `jq`).

## 7. Failure drills

Run each drill against instance 1 at 2,000 rps (`F` applies), after a 90 s warm-up run that leaves
L1 and Redis hot. Keep instance 2 running (D4 needs it). Use `--warmup 5s` in the measured window to skip the breaker's detection time; record the first
5 s separately and report what the user saw.

```sh
fault() { curl -s -X POST localhost:6391/faults -d "$1"; echo; }          # clear: curl -s -X DELETE localhost:6391/faults
run()   { sdm load http --url http://localhost:8090 --path-file $W/baseline-paths.txt --rps $(sc 2000) --duration "$2" --warmup "${3:-0s}" \
            --timeout 1s --concurrency 512 --interval 5s --report json --out "$W/$1.report.json"; }
```

* **D1: Redis down.** `fault '{"refuse":true}'`; `run d1 60s 5s`; also repeat with `fault '{"blackhole":true}'` (connections hang). Clear; `run d1-recovery 60s 30s`.
  Measure: 2xx share, p99, `breaker_state` timeline, max in-flight DB queries, number of `X-Cache: stale`, `healthz` status. Pass: S-7.
* **D2: Redis slow.** `fault '{"latency_ms":200}'`; `run d2 60s 5s`. Pass: S-8. Explain with Little's law the connection count you would have held with a 1,000 ms timeout.
* **D3: Redis returns empty.** `fault '{"refuse":true}'`; `docker compose -f infra/compose/redis.yml exec -T redis redis-cli flushall`; clear the fault; `run d3 120s`.
  Pass: S-9. Record the time for the `hit_l2` ratio to return above 50%.
* **D4 (required, paper plus one command): a deploy.** Restart one instance (`kill` and start it again) during a baseline run
  and show origin rate vs `D` (R-22).

For every drill, write in the design doc: what you predicted before running, what you measured, and what you changed.

## 8. Deliverables

Directory layout (names are suggestions; the content is required):

```
catalog-cache/
  design.md          design document, section 8.1
  service/           your implementation, any language, with a README that says how to build and start it
  accept/            A1-A11 scripts and lib.sh
  results/           JSON reports, counters.txt, dbconc.txt, drill timelines, charts or tables
  RUNBOOK.md         per templates/runbook.md: dashboards, alerts, "Redis down", "hit ratio dropped", "stale data" procedures
  postmortem.md      per templates/postmortem.md, for the worst drill you ran (blameless, with timeline and actions)
  adr/               at least three ADRs per templates/adr.md (invalidation scheme, stampede strategy, L1 design)
  SELF-ASSESSMENT.md the rubric of section 9, scored with a link to evidence for each criterion
```

### 8.1 Design document (follow `templates/design-doc.md`; keep every heading)

| Section | What this project expects in it |
|---|---|
| 1 Summary | The headline design in 5 sentences and the three numbers that matter (hit ratio, p99, `D`). |
| 2 Requirements | FR1-FRn from R-1..R-13, NFR table copied from S-1..S-9 with how measured; non-goals (for example no CDN, no multi-region). |
| 3 Estimation | Zipf hit-ratio curve for 1M products from `sdm sim cache` (command, seed `6001`); Redis memory = entries x (document bytes + overhead) x fragmentation with your **measured** bytes per entry; miss stream at your expected steady hit ratio (section 4.2 bounds it near 77%) versus `D`; p99 mixture formula for S-1; the miss stream at hit ratio 0 (cold Redis) vs `D` and what that implies; sensitivity: which assumption 3x wrong breaks the design. |
| 4 API | The contract of 3.1 plus your headers, error model, retry safety (which calls are safe to retry: GET yes, PUT idempotent only as a "set", not an increment). |
| 5 Data model | Access patterns (point read, update), the `products` table, cache keys, value encoding, TTLs, tombstone/version layout. ERD of Postgres tables plus a table of Redis keys. |
| 6 Architecture | Component diagram (Mermaid), sequence diagrams for: hit, miss with coalescing, write with invalidation, Redis-down read. |
| 7 Trade-offs considered | Minimum three decisions, each with options and measured evidence: (a) invalidation scheme (delete, versioned tombstone, lease, CDC), (b) stampede protection (singleflight, lock, XFetch, SWR) with Lab-4-style counts from your service, (c) eviction policy and `maxmemory` with sim curves, (d) L1 on/off and its staleness cost. |
| 8 Failure analysis | The table of the template filled for: Redis down, slow, flushed, one instance restarted, Postgres slow, Postgres down, lost invalidation, tombstone expired early, flash sale, random-id attack. Mark which were tested (D1-D4, A6, A7) and which are paper-only. 8.1 overload at 1.5x and 10x peak; 8.2 consistency risks and the staleness bound; 8.3 abuse. |
| 9 Capacity plan | Instances, Redis memory, DB connections; measured vs predicted p99 and hit ratio; first bottleneck and growth to 10M products (memory x10: what changes?). |
| 10 Rollout | A cache introduction plan: shadow reads, canary 1%/25%/100% with hit-ratio and p99 abort criteria, a kill switch (`mode=nocache`) and why the kill switch is itself dangerous at full load (the DB ceiling). |
| 11 Open questions | At least three real ones (for example CDC, per-tenant prices, `Vary`). |
| Appendix A | Table: experiment, exact command with seed, result, conclusion. Every number in the document maps to a row. |

## 9. Grading rubric

100 points. Each criterion is scored at one of four levels; the table gives the points and what each level means.
Score yourself first (`SELF-ASSESSMENT.md`), then compare with a reviewer if you have one.

| Criterion (weight) | Exemplary (100%) | Proficient (75%) | Developing (40%) | Insufficient (0-10%) |
|---|---|---|---|---|
| **Cache semantics and API** (10) | A1-A3 pass; headers, ETag/304, TTL jitter, `X-Cache` exact; no key without TTL | A1-A3 pass with minor gaps (for example no 304) | Works on the happy path; wrong statuses for errors | Errors cached as 404, or wrong data served |
| **Consistency** (15) | A5 and A6 pass: 0/200 stale for races A, B, C; 99.9% freshness within 2 s; the 300 s bound enforced by the TTL cap and demonstrated; explanation of what versions do and do not give | Race B and C fixed, A not tested, or freshness measured but bound argued only on paper | Delete-after-write only; races not reproduced | Delete-before-write or update-on-write without versions; no measurement |
| **Stampede, penetration, hot keys** (10) | A4 passes for one and two instances; flash stream p99 met without waiting on origin at soft expiry; negative caching and validation; hot SKU analysis with numbers | A4 passes; flash p99 met; penetration handled by one mechanism | Coalescing present but fails with two instances or at soft expiry | None, or only a longer TTL |
| **SLO attainment, with evidence** (20) | S-1 to S-5 pass three consecutive full replays; raw reports archived; regression explained for any failed run | S-1 to S-5 pass once; evidence archived | Most SLOs pass on a reduced scale factor, documented | No full replay, or numbers without commands |
| **Failure drills and degradation** (20) | D1-D4 executed, S-7 to S-9 pass; breaker, timeout, limiter, stale-serve each shown to matter (before/after numbers); healthz stays 200; no metastable state; Little's-law reasoning correct | D1 and D2 pass; D3 passes with manual intervention; ladder partly measured | Timeouts and breaker present but no measured drills | Redis outage takes the service down |
| **Observability and measurement** (5) | All R-24 series, per-result latency histograms, charts or tables per 5 s of each drill; hit ratio per window computed from counters | Metrics present, windows computed by hand | Totals only | No metrics |
| **Estimation and capacity plan** (10) | Section 3 and 9 complete; predictions versus measurements within 20% or discrepancies explained; 10M-product growth plan correct | Estimates present; measured values added; minor arithmetic slips | Estimates without derivation | No numbers |
| **Design document and operations artifacts** (10) | All template headings, trade-offs with evidence, ADRs, runbook, postmortem; every number traceable to Appendix A; open questions honest | Complete but evidence thin in places | Template filled loosely; few numbers | Missing sections |

Pass mark: 70. A score above 90 requires every acceptance script green and the design document defensible in a
30-minute review with a skeptical reviewer (use `templates/review-checklist.md`).

## 10. Stretch goals

1. **CDC or outbox invalidation.** Replace the in-request `DEL` with a transactional outbox table and a relay (or logical
   replication consumer); show the lost-invalidation test A6 now converges in seconds, not at TTL; measure invalidation lag.
2. **10M products** (full path): repeat M0 estimation and the replay; show the hit-ratio curve shifts and decide whether Redis memory
   or a Redis Cluster (`infra/compose/redis-cluster.yml`) is needed; run the hot-key experiment of lab 6 with your flash SKUs.
3. **Compound failure.** Redis down **during** the flash window. Predict, run, and report what happens to S-2; add the one
   mechanism that rescues it (hint: the flash SKUs are exactly the keys L1 holds best).
4. **Mass invalidation.** A price-list update touching 500,000 products: implement a namespace version in the keys,
   compare O(1) invalidation with deleting 500,000 keys on Redis latency (`--latency-history`) and origin load.
5. **W-TinyLFU or 2Q admission in L1**, evaluated by replaying the trace with and without a scan (a bot walking all ids in order).
6. **Sentinel failover.** Use the Sentinel nodes of `redis.yml` (stop the primary), make the service rediscover the primary, and measure the
   writes lost, the invalidations lost, and the stale window; propose the fix.
7. **Batch endpoint.** `GET /v1/products?ids=1,2,...,20` with partial-hit handling (`MGET`), and measure the all-hit ratio
   `h^20` of the README against your service's measured per-page latency.
8. **HTTP caching at the edge.** Put an `nginx` micro-cache (`proxy_cache_lock on`, `proxy_cache_use_stale updating`) in front of
   your service and compare origin and Redis load for the flash stream.
9. **Beat the TTL ceiling.** Raise the steady-state hit ratio above 90% (section 4.2 says a 3,600 s TTL gives 92.4%) while keeping the
   300 s worst-case staleness promise, using event-driven invalidation (stretch 1) and a short *revalidation* interval
   (a conditional `SELECT version` per entry instead of a full reload). Report the new origin load and the cost.
