# Module 06 labs: Caching

Ten hands-on labs. They follow the lesson in `README.md` (section numbers are referenced as "L-x.y"). All labs
are **language-agnostic**: whenever you must write a program, the behaviour is specified through HTTP, SQL, CLI
output and acceptance checks, and you may use any language. Tools: `sdm` (see `tools/CONTRACT.md`), Docker
Compose stacks from `infra/compose/`, `psql`, `pgbench`, `redis-cli`, `redis-benchmark`, `curl`, `jq`, `awk`.

Every number in "Expected observations" is a range or a shape, not a promise. Where a value depends on your
hardware, the label **(hardware-dependent)** says so and tells you how to establish your own baseline. Where a
value is derived from theory (Zipf sums, formulas) the derivation is in the README and the number is exact up to
sampling noise.

| Lab | Topic | Stacks | Needs your own service? | Time |
|---|---|---|---|---|
| 1 | Key traces, Zipf skew, sampling | none | no | 1 h |
| 2 | Eviction policies and hit-ratio curves | none | no | 1.5 h |
| 3 | Cache-aside in front of Postgres | `postgres.yml`, `redis.yml` | yes | 2.5 h |
| 4 | Stampede reproduction and fixes | `redis.yml` (+ `sdm backend`) | yes | 2.5 h |
| 5 | Consistency races and versioned fills | `postgres.yml`, `redis.yml` | yes | 2.5 h |
| 6 | Hot key on Redis Cluster | `redis-cluster.yml` | no | 1.5 h |
| 7 | Avalanche: synchronized vs jittered TTL | `redis.yml` (+ `sdm backend`) | part B only | 1.5 h |
| 8 | Memory sizing and eviction in Redis | `redis.yml` | no | 1.5 h |
| 9 | Penetration, negative caching, Bloom filter | `postgres.yml`, `redis.yml` | yes | 2 h |
| 10 | Redis down and Redis slow: degradation ladder | `redis.yml` (+ `sdm backend`, `sdm proxy`) | yes | 3 h |

## 0. Common setup

Run everything from the repository root. Build the toolbox once:

```sh
( cd tools && cargo build --release )
export PATH="$PWD/tools/target/release:$PATH"
sdm gen keys --help | head -5          # sanity check; must print usage, exit 0
export W=/tmp/sdm-m06 && mkdir -p "$W"  # scratch directory for traces and reports
```

Shell helpers used by several labs (paste into your shell, or save as `$W/env.sh` and `source` it):

```sh
psqlx() { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
rcli()  { docker compose -f infra/compose/redis.yml exec -T redis redis-cli "$@"; }
# Convert `sdm gen keys` rows (ts_offset_ms,op,key) into request paths. If your smallest key is 0 and
# product ids start at 1, run with OFFSET=1. Check with: head -3 file; cut -d, -f3 file | sort -n | head -1
keys2paths() { awk -F, -v off="${OFFSET:-0}" '{k=$3; gsub(/[^0-9]/,"",k); print "/products/" (k+off)}'; }
# One-line summary of an `sdm load http --report json --out FILE` report (the final object of the file).
summ() { jq -s -c 'last | {sent,ok_2xx,achieved_rps,dropped_client,status_counts,errors,p50:.latency_ms.p50,p99:.latency_ms.p99,p999:.latency_ms.p999}' "$1"; }
# Read one counter/gauge from the lab service (see 0.2): metric 'origin_requests_total'
metric() { curl -s localhost:8090/metrics | awk -v m="$1" '$1==m {print $2}'; }
```

### 0.1 Shared dataset: the `products` table

Used by labs 3, 5, 9 and the project. The extra `version` column is what the consistency labs rely on.

```sql
CREATE TABLE IF NOT EXISTS products (
  id           bigint      PRIMARY KEY,
  sku          text        NOT NULL UNIQUE,
  title        text        NOT NULL,
  category     text        NOT NULL,
  price_cents  bigint      NOT NULL,
  currency     text        NOT NULL,
  stock        integer     NOT NULL,
  created_at   timestamptz NOT NULL,
  version      bigint      NOT NULL DEFAULT 1
);
```

Load (**quick path 1M rows**, a few seconds to a minute; **full path 20M rows**, 5-20 minutes and about 5 GB of
disk in the Docker volume; 100M rows needs about 25 GB and is optional):

```sh
docker compose -f infra/compose/postgres.yml up -d
until docker compose -f infra/compose/postgres.yml exec -T postgres pg_isready -U app -d app; do sleep 1; done
psqlx <<'SQL'
CREATE TABLE IF NOT EXISTS products (
  id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category text NOT NULL,
  price_cents bigint NOT NULL, currency text NOT NULL, stock integer NOT NULL,
  created_at timestamptz NOT NULL, version bigint NOT NULL DEFAULT 1);
SQL
sdm gen products --count 1m --seed 6003 --no-header \
 | psqlx -c "COPY products (id,sku,title,category,price_cents,currency,stock,created_at) FROM STDIN WITH (FORMAT csv)"
psqlx -c "ANALYZE products" -c "SELECT count(*), min(id), max(id) FROM products"
```

Expected: `count = 1000000`, `min = 1`, `max = 1000000`. (For the full path use `--count 20m`; everything else is
unchanged. Never reload with the same ids: `TRUNCATE products` first.)

### 0.2 The lab service (you write it, in any language)

Labs 3, 4, 5, 7 (part B), 9 and 10 need one small HTTP service in front of a data source. You build it **once**,
growing it lab by lab; the project (`project.md`) is its production-grade form. It is specified only by
behaviour, so use whatever language and libraries you like. Listen on `PORT` (use 8090).

| Aspect | Specification |
|---|---|
| Config at process start | `PORT`, `REDIS_ADDR` (host:port), and one origin: `PG_DSN` (Postgres, `products` table) **or** `ORIGIN_URL` (an `sdm backend`; the service issues `GET $ORIGIN_URL/work?ms=0` per load and synthesizes the product document deterministically from the id, ignoring the body). |
| `GET /products/{id}` | `200` with JSON `{"id","sku","title","category","price_cents","currency","stock","version"}`; `404 {"error":"not_found"}` for unknown ids; `400` for a non-numeric or non-positive id; `503` if the data source failed (never `404` for a failure). Response headers `X-Cache: hit_l1\|hit_l2\|miss\|stale\|negative\|bypass` and `X-Product-Version: N`. |
| `PUT /products/{id}` | Body `{"price_cents": N}`. Runs `UPDATE products SET price_cents=$1, version=version+1 WHERE id=$2 RETURNING ...` (or the origin equivalent), then invalidates per config. `200` with the new document if the **database** commit succeeded, even if the cache invalidation failed (increment `invalidation_failures_total`); `404` if no row. |
| Cache keys | Redis key `product:{id}` (the value type is yours: string, hash, whatever). Tests only inspect it with `EXISTS`, `TTL`, `DEL`. |
| `GET /metrics` | Prometheus text format. Counters: `cache_requests_total{result="hit_l1\|hit_l2\|miss\|stale\|negative\|shed\|error"}` (a request that waited for an origin load, as leader or follower, counts as `miss`), `origin_requests_total` (actual loads sent to the origin), `cache_errors_total{kind="timeout\|conn"}`, `invalidation_failures_total`. Gauges: `origin_inflight`, `breaker_state` (0 closed, 1 open, 2 half-open). |
| `GET /healthz` | `200` always while the process is alive (even if Redis is down). |
| `POST /__admin/config` | JSON with any subset of the keys below, effective immediately, no restart. `GET /__admin/config` echoes them. Implement only the keys the current lab uses; ignore unknown keys. |

Admin config keys (defaults in parentheses):

| Key | Meaning |
|---|---|
| `mode` (`aside`) | `nocache` (always the origin), `aside` (plain cache-aside), `singleflight` (in-process coalescing), `lock` (distributed lock `SET lock:product:{id} token NX PX 5000`), `xfetch` (probabilistic early refresh), `swr` (soft TTL + serve stale + one background refresh) |
| `ttl_seconds` (300), `ttl_jitter_pct` (0) | Positive TTL; jitter draws TTL uniformly in `ttl*(1 +/- pct/100)` |
| `negative_ttl_seconds` (0) | TTL for caching "not found"; 0 disables |
| `invalidate` (`delete_after_write`) | `none`, `delete_before_write`, `delete_after_write`, `update_cache`, `versioned` (tombstone + compare-and-set fill, L-8.5) |
| `fill_delay_ms` (0) | Test hook: sleep between reading the origin and writing the cache on a fill |
| `write_delay_ms` (0) | Test hook: sleep between the two steps of a write (DEL then UPDATE; UPDATE then DEL; commit then cache SET) |
| `cache_timeout_ms` (1000) | Timeout for each Redis call |
| `breaker` (false) | Circuit breaker around Redis: open after 5 consecutive failures or timeouts, half-open probe after 2 s |
| `l1_entries` (0), `l1_ttl_ms` (2000) | In-process cache; 0 disables |
| `serve_stale` (false) | If the origin cannot be reached or is shed, serve an expired L1/L2 entry (`X-Cache: stale`) |
| `origin_max_concurrent` (0) | Bound on concurrent origin loads (0 = unbounded); excess requests are shed with `503` and `Retry-After: 1` |
| `loader_timeout_ms` (5000) | Timeout of one origin load (also bounds what singleflight followers wait) |
| `bloom` (false) | Reject ids that a startup-built Bloom filter says do not exist (`404` without any lookup) |

Acceptance check for 0.2 before you start any lab (copy-paste):

```sh
curl -s -o /dev/null -w '%{http_code}\n' localhost:8090/healthz           # 200
curl -s localhost:8090/products/1 | jq .id                                # 1
curl -s -o /dev/null -w '%{http_code}\n' localhost:8090/products/0        # 400
curl -s -o /dev/null -w '%{http_code}\n' localhost:8090/products/99999999 # 404
curl -s localhost:8090/metrics | grep -c '^cache_requests_total'         # >= 1
```

### 0.3 Conventions

* Seeds: every lab states its seeds. Use them; your numbers should match mine in shape and, for the pure
  `sdm gen`/`sdm sim` labs, within sampling noise.
* Quick path vs full path: the quick path finishes the lab on a laptop in the stated time. The full path (larger
  data, longer runs) is where tail latency, cold caches and memory pressure become visible. Do the quick path
  first; run the full path for labs 3, 4, 8 at least.
* Always warm up (`--warmup`) before measuring, and run each measurement twice. If two runs of the same
  configuration differ by more than about 15% in p99, something else on the machine is interfering; close
  other workloads.
* Cleanup is at the end of each lab. `docker compose ... down -v` deletes volumes: that is intended.

---

## Lab 1: Key traces, skew and what a trace tells you

**Goal.** Generate access traces with different popularity shapes, measure their skew from the raw data, and
verify the README table (L-3) against measurement. Learn how much trace length you need to trust a skew estimate.

**Prerequisites.** `sdm` built; no containers.

**Tasks.**

1. Generate three traces over a 1M-key space, 5M requests each (quick path: `--count 2m`):
   ```sh
   for s in 0.8 1.0 1.2; do
     sdm gen keys --count 5m --seed 601 --keyspace 1m --dist zipf:$s --read-ratio 0.95 --no-header --out $W/z$s.csv
   done
   sdm gen keys --count 5m --seed 601 --keyspace 1m --dist uniform --read-ratio 0.95 --no-header --out $W/uni.csv
   sdm gen keys --count 5m --seed 601 --keyspace 1m --dist hotset:0.01:0.9 --read-ratio 0.95 --no-header --out $W/hot.csv
   head -3 $W/z1.0.csv     # note the row format: ts_offset_ms,op,key
   ```
2. Determinism check: regenerate `z1.0.csv` into `$W/z1.0.again.csv` with the same seed and confirm `cmp` reports
   no difference; regenerate with `--seed 602` and confirm the rows differ but the skew (task 3) does not.
3. Compute per-key request counts and the share of traffic taken by the top 1, 1,000, 10,000 and 100,000 keys:
   ```sh
   topshare() { cut -d, -f3 "$1" | sort | uniq -c | sort -rn | awk -v T="$(wc -l < "$1")" \
     '{c[NR]=$1} END{n=split("1 1000 10000 100000",ks," "); for(i=1;i<=n;i++){s=0; for(j=1;j<=ks[i]&&j<=NR;j++)s+=c[j]; printf "top %-7s %6.2f%%\n", ks[i], 100*s/T}; print "distinct keys seen:", NR}'; }
   for f in z0.8 z1.0 z1.2 uni hot; do echo "== $f"; topshare $W/$f.csv; done
   ```
4. Compute the distribution of per-key counts and its percentiles:
   `cut -d, -f3 $W/z1.0.csv | sort | uniq -c | awk '{print $1}' | sdm util histogram -`.
5. Compare with the theoretical static top-C hit ratio for N = 1M (table below) and record the difference.
6. Check the read ratio: `cut -d, -f2 $W/z1.0.csv | sort | uniq -c` and compare with `--read-ratio 0.95`.
7. Generate a `latest` trace (`--dist latest`, same size) and describe in two sentences how its per-key count
   distribution differs from Zipf (take the top-100 share, and look at which key ids are hot in the first and last
   100k rows).

**What to measure.** Top-K traffic share for K in {1, 1,000, 10,000, 100,000}; distinct keys seen; the count
histogram percentiles (p50, p99, max); read fraction; determinism (`cmp` exit status).

**Expected observations.** Theory (exact for N = 1M keys, from the README formulas) and what you should *measure*
on a 5M-request sample (the measured top-K share is chosen after the fact from the sample, so it is biased upward,
most for flat distributions):

| Trace | top 1 | top 1,000 | top 10,000 | top 100,000 |
|---|---|---|---|---|
| zipf 0.8, theory | 1.3% | 20.7% | 36.2% | 60.9% |
| zipf 1.0, theory | 6.9% | 52.0% | 68.0% | 84.0% |
| zipf 1.2, theory | 19.0% | 82.2% | 91.0% | 96.5% |
| uniform, theory | 0.0001% | 0.1% | 1% | 10% |
| uniform, **measured** (5 requests per key on average: Poisson noise) | about 0.0004% (about 19 requests) | about 0.28% | about 2.4% | about 18% |
| hotset 1% / 90%, theory | 0.009% | 9% | 90% | 90.9% |

* Zipf rows: measured values within about 1 point of theory (top-1 within about 0.3 points).
* The uniform row is the lesson: the *measured* top-100,000 share of a uniform trace is about 18%, not 10%, because
  with 5 requests per key on average, the keys that happened to draw 8-15 requests look "popular". A skew
  estimate from a short trace over a large keyspace is inflated.
* Distinct keys seen in 5M requests: zipf 0.8 about 840k, zipf 1.0 about 570k, zipf 1.2 about 235k, uniform about 993k
  (`1 - e^-5` of the keyspace).
* Determinism: same seed gives byte-identical files; a different seed gives different keys and about the same shares.

**Break it.** Make the measurement lie: regenerate zipf 1.0 with a 100M keyspace and only 1M requests
(`--keyspace 100m --count 1m --seed 601`) and run `topshare`. Observe that distinct keys seen is close to the
request count, that the top-1,000 share is far above zipf 1.0 theory for N = 1M but the *measured per-key counts
are mostly 1*. Then truncate the 1M-keyspace trace to its first 10,000 rows and measure again.

**Reflection.**
1. Why does a trace with request count comparable to the keyspace make skew and working-set estimates unreliable?
   How many requests per key do you want on average before trusting a hit-ratio curve for the tail?
2. At zipf 1.0 over 1M keys, a cache holding 1,000 keys serves 52% of reads. Does adding 10x memory add 10x hit
   ratio? How many points does each 10x buy, and where does that come from in the formula?
3. Which of these trace shapes would you refuse to put a cache in front of, and why?
4. The trace says 5% of requests are writes. What does that do to the cache-aside hit ratio of the most popular key?

**Cleanup.** `rm -f $W/*.csv` (keep `z1.0.csv` for labs 2 and 3).

---

## Lab 2: Eviction policies and hit-ratio curves

**Goal.** Build hit-ratio-versus-capacity curves with `sdm sim cache` for every available policy, compare to the
static optimum and Che's approximation, then show scan pollution and which policies resist it (L-3, L-9, L-10).

**Prerequisites.** Lab 1 traces (`z1.0.csv`, 5M rows, N = 1M, seed 601). No containers.

**Tasks.**

1. Sweep capacity for each policy on the zipf 1.0 trace:
   ```sh
   for p in lru lfu fifo clock random 2q arc; do
     echo "== $p"
     sdm sim cache --policy $p --capacity 10000 --sweep "1000,10000,100000" --trace $W/z1.0.csv
   done | tee $W/policy-sweep.txt
   ```
   (If your build rejects `--capacity` together with `--sweep`, drop `--capacity` and note it under Tool requests.)
2. Tabulate hit ratio for each policy at each capacity next to the static top-C optimum: 52.0%, 68.0%, 84.0%
   for C = 1,000, 10,000, 100,000 (Lab 1 table).
3. Che's approximation: write a small program (any language) that takes the exact Zipf probabilities p_i = 1/(i^1.0 H)
   for N = 1M, the request rate normalized to lambda = 1 request per unit time, solves
   `sum_i (1 - exp(-p_i * T)) = C` for T by bisection, and prints `sum_i p_i * (1 - exp(-p_i * T))` as the predicted
   LRU hit ratio. Run it for C = 1,000, 10,000, 100,000 (acceptance: the sum at the solved T equals C within
   0.5) and compare with the simulated LRU numbers.
4. Build a scan-polluted trace by interleaving each zipf request with one request for a (nearly) never-repeating
   key, then sweep again:
   ```sh
   sdm gen keys --count 5m --seed 6022 --keyspace 50m --dist uniform --read-ratio 1.0 --no-header --out $W/scan.csv
   paste -d'\n' $W/z1.0.csv $W/scan.csv > $W/polluted.csv     # 10M rows, 50% pollution
   for p in lru lfu 2q arc clock; do echo "== $p"; sdm sim cache --policy $p --capacity 10000 --sweep "10000,100000" --trace $W/polluted.csv; done
   ```
   Report the hit ratio over the **zipf half only**: overall ratio divided by 0.5 (the scan half essentially never hits).
5. Add a mild drift: concatenate the zipf trace with a uniform trace for the second half (`cat z1.0.csv uni.csv`,
   uni from Lab 1) and see which policy recovers fastest (compare the second-half ratio).
6. Full path: repeat tasks 1-2 with a 20M keyspace and 50M requests (`--seed 602`, `--keyspace 20m --count 50m`) and
   capacities 10k, 100k, 1m, 10m. Expect a runtime of minutes and a few GB of memory in the simulator.

**What to measure.** Hit ratio per (policy, capacity); gap to the static optimum in points; zipf-half hit ratio
under pollution; simulator wall time per policy (a rough proxy for per-access overhead).

**Expected observations** (shapes, approximate, trace-dependent):

* Every curve is concave on a log x-axis: each 10x capacity adds a roughly constant 14-19 points over
  C = 1,000 to 100,000 at s = 1.0 (static optimum: 52.0 -> 68.0 -> 84.0, 16 points per decade).
* The static optimum (52.0 / 68.0 / 84.0 for C = 1,000 / 10,000 / 100,000) is the ceiling for a stationary trace.
  LFU lands within 1-3 points of it. **LRU is well below it**: Che's approximation (computed for this exact
  distribution) gives 40.3% / 58.5% / 77.9%, i.e. 12 / 9.5 / 6 points under the optimum, and the simulation should
  agree within about 1-2 points. FIFO and random sit a few points under LRU. CLOCK tracks LRU within about 1 point.
  2Q and ARC land between LRU and LFU on this stationary trace.
* On the polluted trace (half the requests are one-hit wonders) LRU behaves like a clean LRU of half the capacity,
  because the insertion rate doubles and residence time halves: expect its zipf-half hit ratio at C = 10,000 to fall
  from about 58% to about 53% (about the clean value at C = 5,000) and at C = 100,000 from about 78% to about 72%,
  roughly 5-6 points. LFU, 2Q and ARC lose 0-3 points. The ordering is robust; the exact gaps are not.
* Time per policy: FIFO/random/CLOCK fastest, ARC and 2Q slower.

**Break it.** Shrink the cache below the working set of the hot head: `--capacity 100` on the polluted trace,
and `--capacity 5000000` (more than the keys seen) on the clean trace. Show that at capacity >= distinct keys all
policies converge (the compulsory-miss floor: 1 - distinct/requests) and that at tiny capacity policy differences
shrink in absolute terms. Explain why "pick the right policy" matters least at both extremes.

**Reflection.**
1. Residence time of an LRU entry is roughly C divided by the insertion rate. Use it to explain why a
   fixed-size scan hurts more when the cache is small and the scan is fast.
2. Why can LFU beat LRU here but lose on a trace whose popularity drifts?
3. `sdm sim` offers no TinyLFU. From L-9 and the count-min sketch in L-13.3, predict where W-TinyLFU would land
   on the polluted trace and write it as a falsifiable statement with numbers (this goes under Tool requests too).
4. A 100k-entry cache at 84% static hit ratio vs 1M entries at 90%: what does the extra 900k entries buy in backend
   load for R = 20,000 req/s? (Answer: backend goes from 3,200/s to 2,000/s.)

**Cleanup.** `rm -f $W/polluted.csv $W/scan.csv`.

---

## Lab 3: Cache-aside in front of Postgres

**Goal.** Measure the real latency and load effects of cache-aside: DB ceiling, hit-path and miss-path latency,
the hit-ratio formula against reality, and the cold-start cost of losing the cache (L-4, L-6, L-8.4).

**Prerequisites.**

```sh
docker compose -f infra/compose/postgres.yml up -d
docker compose -f infra/compose/redis.yml up -d redis       # only the primary; replica/sentinels not needed
until rcli ping 2>/dev/null | grep -q PONG; do sleep 1; done
rcli config get maxmemory-policy   # allkeys-lru (set by the compose file), maxmemory 256mb
```
Load the `products` table (0.1, 1M rows for the quick path, 20M for the full path). Start your lab service
(0.2) with `PG_DSN` pointing at `localhost:5432` (user `app`, password `app`, database `app`) and
`REDIS_ADDR=localhost:6379`, `mode=nocache` initially. Build the request files:

```sh
sdm gen keys --count 2m --seed 603 --keyspace 1m --dist zipf:1.0 --read-ratio 1.0 --no-header | keys2paths > $W/zipf-paths.txt
# (full path: --keyspace 20m)
head -2 $W/zipf-paths.txt; sort -t/ -k3 -n $W/zipf-paths.txt | head -1   # fix OFFSET if the smallest id is /products/0
echo /products/42 > $W/one-path.txt
seq 500001 600000 | sed 's#^#/products/#' > $W/cold-paths.txt          # 100k distinct ids, each read once
```

**Tasks.**

1. **DB ceiling.** Create a point-read script inside the Postgres container and run `pgbench`:
   ```sh
   docker compose -f infra/compose/postgres.yml exec -T postgres sh -c 'cat > /tmp/lookup.sql' <<'EOF'
   \set id random(1, 1000000)
   SELECT id, sku, title, category, price_cents, currency, stock, version FROM products WHERE id = :id;
   EOF
   docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -U app -d app -n -f /tmp/lookup.sql -c 16 -j 4 -T 30 -P 10
   ```
   Record transactions per second and average latency. (Use `random(1, 20000000)` on the full path.)
2. **Service without cache.** `POST /__admin/config {"mode":"nocache"}`. Ladder the offered load and find where p99
   crosses 50 ms:
   ```sh
   for r in 500 1000 2000 4000 8000; do
     sdm load http --url http://localhost:8090 --path-file $W/zipf-paths.txt --rps $r --duration 40s --warmup 10s \
       --timeout 2s --report json --out $W/nocache-$r.json; echo "rps=$r $(summ $W/nocache-$r.json)"
   done
   ```
3. **Hit path vs miss path.** Switch to `mode=aside`, `ttl_seconds=300`. Measure the hit path by warming one key and
   hammering it; measure the miss path with `cold-paths.txt` after `rcli flushall` (every request is a first read):
   ```sh
   curl -s -X POST localhost:8090/__admin/config -d '{"mode":"aside","ttl_seconds":300,"ttl_jitter_pct":10,"invalidate":"delete_after_write"}'
   curl -s localhost:8090/products/42 >/dev/null
   sdm load http --url http://localhost:8090 --path-file $W/one-path.txt --rps 1000 --duration 30s --warmup 5s --report json --out $W/hitpath.json
   rcli flushall
   sdm load http --url http://localhost:8090 --path-file $W/cold-paths.txt --rps 500 --duration 100s --report json --out $W/misspath.json
   ```
   Note `c` (hit p50) and `m` (miss p50).
4. **The formula.** `rcli flushall`, then replay the zipf paths at 2,000 rps for 120 s (no `--warmup`, so the counters
   and the client agree on the same 240,000 requests). Read the counters before and after:
   hit ratio `h = 1 - delta(miss)/delta(all cache_requests_total)`. Compute the predicted mean
   latency `h*c + (1-h)*m` and compare with the measured mean.
5. **Database load.** `psqlx -c "SELECT pg_stat_statements_reset()"` before the run in task 4; afterwards:
   ```sql
   SELECT calls, round(mean_exec_time::numeric, 3) AS mean_ms
   FROM pg_stat_statements WHERE query ILIKE '%FROM products WHERE id%' ORDER BY calls DESC LIMIT 3;
   ```
   Verify calls ~ `delta(origin_requests_total)` and that it equals `(1-h) x requests`.
6. **Capacity.** `rcli info memory | grep -E 'used_memory_human|maxmemory_human'` and `rcli info stats | grep -E 'evicted_keys|keyspace_'`.
   Estimate bytes per cached product and whether 1M products fit in 256 MB.
7. **Cold start.** Run the zipf paths at 2,000 rps for 180 s with `--interval 5s`; at t = 60 s run `rcli flushall` in
   another terminal. Record, per 5 s interval, p99 and (via `psqlx -c "SELECT count(*) FROM pg_stat_activity WHERE state='active'"`
   sampled each second) peak active DB connections; compute time until the hit ratio recovers to 90% of its
   pre-flush value.

**What to measure.** pgbench tps and latency; `nocache` p99 vs offered load; hit-path and miss-path p50/p99; hit
ratio h; predicted vs measured mean latency; `pg_stat_statements.calls` vs requests; Redis `used_memory` per key;
p99 and DB active connections around the flush; recovery time.

**Expected observations.**

* **(hardware-dependent)** pgbench: 10k-60k tps on a laptop with 16 clients, avg latency 0.3-1.5 ms for a warm 1M-row
  table that fits in `shared_buffers`; much lower on the 20M-row path if the working set exceeds 256 MB
  (disk reads: 1-5 ms, tps drops 2-10x). Use your own number as "the DB ceiling" below.
* `nocache`: p99 stays under 20 ms until you approach your service's own limit (the DB ceiling divided by the
  per-request cost, typically 3k-15k rps through an HTTP service), then rises sharply: the hockey stick of Module 02.
* Hit path p50: 0.5-3 ms through the service; miss path p50: hit path + 1-5 ms (Postgres 0.3-2 ms plus the failed
  lookup and the fill `SET`). Miss/hit ratio: 2x-8x. The p99 of the *miss path* is wider than its p50.
* Hit ratio, cold start, 240,000 zipf-1.0 requests over 1M keys: an infinite cache would see about 75,000 distinct
  keys (computed from the Zipf probabilities), so compulsory misses cap the hit ratio at
  `1 - 75,000/240,000 = 69%`. Expect 62-70% (all 75k entries fit in 256 MB at 400 B-1 KB each). With a much longer run
  the ratio climbs toward the static-optimum-like 80-90% for the capacity you have (capacity-bound: 256 MB holds
  roughly 250k-600k entries of 400 B-1 KB). State your own numbers.
* Predicted vs measured mean latency within about 15% (the formula ignores queueing in the service).
* `pg_stat_statements.calls` within a few percent of `delta(origin_requests_total)`.
* After `flushall`: hit ratio collapses to near 0, DB active connections jump to the pool size, p99 jumps to
  the miss-path p99 or beyond, and recovery to 90% of the old hit ratio takes tens of seconds to minutes: it
  is the refill rate (misses per second times fill) against the Zipf head (the head refills within seconds, the
  tail never does).

**Break it.** (a) Set `ttl_seconds=2`, `ttl_jitter_pct=0` and rerun task 4: show how hit ratio, DB load and p99
change with an aggressive TTL, and compare with the per-key formula `r*T/(r*T+1)` for the hottest key (about 7% of
2,000 rps = 140 req/s, so about 99.6%) and for a median key (almost 0). (b) Run `rcli config set maxmemory 20mb`
and show the eviction-driven hit ratio collapse and `evicted_keys` climbing, then restore `256mb`.

**Reflection.**
1. Where is the p99 of the zipf run determined: by the hit path or the miss path? Use `q = 1 - 0.01/(1-h)`.
2. Your hit ratio is 85%. What would you have to change to reach 95%: more memory, longer TTL, or a different
   policy? Which does the trace say is cheapest?
3. After the flush, the DB connection pool saturated. Which three mechanisms from the README limit that damage?
4. The p50 hit latency is 1 ms but Redis `PING` from `redis-benchmark` is 0.2 ms. Where did 0.8 ms go?

**Cleanup.** Keep the stacks if you continue to Lab 4/5. Otherwise
`docker compose -f infra/compose/redis.yml down -v; docker compose -f infra/compose/postgres.yml down -v`.

---

## Lab 4: Cache stampede, reproduced and fixed

**Goal.** Reproduce a stampede on a single hot key with a slow origin and compare five mitigations by the metric
that matters: **origin requests per TTL cycle** (L-8.1).

**Prerequisites.**

```sh
docker compose -f infra/compose/redis.yml up -d redis
sdm backend --port 9100 --name origin &   # the slow origin; note the PID, kill it at cleanup
sdm util wait-http http://localhost:9100/health --timeout 30s
curl -s -X POST localhost:9100/__admin/config -d '{"latency_ms":{"dist":"const","mean":80},"max_concurrent":50,"queue_len":100}'
```
Start the lab service with `ORIGIN_URL=http://localhost:9100`, `REDIS_ADDR=localhost:6379`, `PORT=8090`. (For
the multi-instance variant start a second instance on 8091.) Hot-key path file: `echo /products/42 > $W/hot.txt`.
`rcli flushall` before each run. Helper for origin counters:

```sh
ostat() { curl -s localhost:9100/__admin/stats | jq -c '{served,rejected,in_flight,queue_depth}'; }
```

**Tasks.**

1. **Naive.** `{"mode":"aside","ttl_seconds":5,"ttl_jitter_pct":0}`. Drive the hot key at 2,000 rps for 60 s:
   ```sh
   ostat > $W/o0.json
   sdm load http --url http://localhost:8090 --path-file $W/hot.txt --rps 2000 --duration 60s --warmup 2s \
     --timeout 2s --interval 1s --report json --out $W/naive.json
   ostat > $W/o1.json; summ $W/naive.json; cat $W/o0.json $W/o1.json
   ```
   Also sample peak origin concurrency during the run: `for i in $(seq 600); do curl -s localhost:9100/__admin/stats | jq .in_flight; sleep 0.1; done | sort -n | tail -1`.
   Compute origin requests per cycle = delta(served + rejected) / 12.
2. Predict first, then measure: with r = 2,000/s and m = 80 ms you expect `r*m = 160` concurrent loads at each
   expiry, against an origin that holds 50 running + 100 queued = 150. Write your prediction (loads per cycle, whether
   503s occur) before reading the results.
3. **Singleflight.** `mode=singleflight`; same run. Origin requests per cycle should be about 1 per instance.
4. **Distributed lock.** `mode=lock` (`SET lock:product:42 <token> NX PX 5000`, losers poll every 10 ms for the
   value for up to 500 ms, then load themselves). Same run.
5. **XFetch.** `mode=xfetch`, beta = 1.0, store delta (the measured last load time) with the value. Same run;
   additionally record `ttl_seconds=5` against the time of origin requests (sample `served` every 100 ms) and
   find how long **before** expiry the refresh happens.
6. **Stale-while-revalidate.** `mode=swr` with soft TTL = `ttl_seconds`=5 and hard TTL 30 s. Same run; compare p99 and the
   `X-Cache: stale` count.
7. **Two instances.** With `mode=singleflight` and two service instances (8090, 8091) driven by two
   concurrent `sdm load` processes at 1,000 rps each, count origin requests per cycle (expect about 2 per cycle:
   one per process) and then switch to `mode=lock` to see the cluster-wide count drop toward 1.
8. Full path: repeat tasks 1 and 3 with 100 distinct hot keys (`seq 1 100 | sed 's#^#/products/#' > $W/hot100.txt`,
   `--rps 5000`, `--duration 120s`, TTL jitter 0) and quote the maximum `in_flight` observed.

**What to measure.** Origin requests per 5 s cycle (delta of `served + rejected`); peak `in_flight` and `queue_depth`
at the origin; `rejected` (503) count; client p50/p99/p999; client 5xx count; `X-Cache` counts via `/metrics`.

**Expected observations.**

* Naive: about 160 origin requests per expiry cycle (the first request of a cycle starts a load that completes
  after 80 ms, and everything arriving in that window also loads: `2000 x 0.08 = 160`), so roughly 1,600-2,000
  origin requests over 12 cycles (a bit more if queueing stretches the window) against an ideal of 12. Peak origin
  `in_flight` hits the cap of 50 and the queue fills; because 160 > 50 + 100 = 150 the origin rejects about 10
  requests per cycle (503 to those clients). A cycle is 10,000 requests, of which about 160 (1.6%) are slow, which is
  more than 1%, so **client p99 sits inside the slow group**: roughly 80-200 ms, while p50 stays at hit latency.
  p999 may reach 250 ms (queue wait) or the timeout.
* Singleflight: 12-13 origin requests (+/- 1 per cycle from timing), 0 rejected. Origin load is fixed, but followers
  still wait for the leader: the same 160 requests per cycle wait uniformly between 0 and 80 ms, so **p99 is
  still about 50 ms** (the 37th percentile from the top of a uniform 0-80 ms wait) and p999 about 80 ms. Coalescing
  protects the origin, not the followers' latency.
* Lock: 12-30 origin requests (losers that time out also load), p99 like singleflight plus up to the 10 ms poll
  interval, extra Redis operations from polling.
* XFetch: refreshes start roughly `delta * ln(r * delta)` before expiry; for delta = 0.08 s and r = 2,000/s that is
  `0.08 x ln(160) = 0.41 s` (expected value; a single run varies). Without a guard, readers arriving during the
  refresh can also trigger one, about one extra on average, so expect 12-30 origin requests in total (1-2.5 per
  cycle). p99 stays at hit latency because no reader waits.
* SWR (with a single-refresher guard): about 12 origin requests, p99 at hit latency, `stale` served for about the
  80 ms refresh window per cycle (about 160 requests per cycle).
* Two instances: singleflight 24-26 total (2 x 12-13); lock about 12-30.
* **(hardware-dependent)** absolute p99s; the counts above are not hardware-dependent unless your service
  cannot sustain 2,000 rps (then lower `--rps` and rescale `r*m`).

**Break it.** (a) Under `mode=singleflight`, make the *leader* hang: `curl -X POST localhost:9100/__admin/config -d '{"fail_mode":"hang"}'`
at t = 20 s with `loader_timeout_ms=5000`. Observe followers stall for the loader timeout, client
`in_flight` reaches `--concurrency 256`, `dropped_client` rises, and the whole endpoint (not just that key) looks
down. Then set `loader_timeout_ms=300`, serve stale on timeout (`serve_stale=true`) and rerun: the error window
shrinks to about 300 ms per cycle and stale data is served. (b) Set `{"fail_mode":"none","latency_ms":{"dist":"const","mean":600}}`
and rerun naive: the window `r*m` becomes 1,200 loads per cycle; show positive feedback (origin queue wait inflates m).

**Reflection.**
1. Why does singleflight not reduce origin load to 1 in a fleet of 200 instances? What would?
2. XFetch costs extra origin load before expiry. Quantify it from your run, and say when that cost is not worth it.
3. SWR returns data older than TTL by design. What bounds the staleness, and which request pays for the refresh?
4. The lock has its own failure mode (crashed holder, lock expiring before the load finishes). Describe each in terms of
   the observable symptoms in Lab 4's metrics.

**Cleanup.** `kill %1` (the `sdm backend`), stop service instances, `rcli flushall`.

---

## Lab 5: Consistency races, reproduced, and the versioned fix

**Goal.** Deterministically reproduce races A, B, C and E from L-8.5, quantify them over repeated trials, then
implement a versioned (tombstone + compare-and-set) fill and show the stale count drop to zero.

**Prerequisites.** Postgres and Redis stacks up, `products` loaded (1,000 rows are enough: `sdm gen products --count 1000 --seed 6005`
with the 0.1 recipe; skip if the lab 3 table exists). Service with `PG_DSN`, `REDIS_ADDR`, `mode=aside`, `ttl_seconds=300`.

```sh
race_b() {  # reader fills slowly while a write commits and invalidates
  id=$1
  curl -s -X POST localhost:8090/__admin/config -d '{"fill_delay_ms":300,"write_delay_ms":0}' >/dev/null
  rcli del product:$id >/dev/null
  curl -s localhost:8090/products/$id >/dev/null &        # reads old row, sleeps 300 ms, then SETs
  sleep 0.1
  curl -s -X PUT localhost:8090/products/$id -H 'Content-Type: application/json' -d "{\"price_cents\": $((100000+id))}" >/dev/null
  wait; sleep 0.1
  seen=$(curl -s localhost:8090/products/$id | jq .price_cents)
  truth=$(psqlx -tA -c "SELECT price_cents FROM products WHERE id=$id")
  [ "$seen" = "$truth" ] && echo ok || echo STALE
}
```

**Tasks.**

1. **Race B.** `invalidate=delete_after_write`. Run `for id in $(seq 1 50); do race_b $id; done | sort | uniq -c`. Then for
   one stale id, show that the cache is stale for the entire TTL: `rcli ttl product:7` (about 300 s) and
   `curl localhost:8090/products/7 | jq .version` vs `psqlx -tA -c "SELECT version FROM products WHERE id=7"`.
2. **Race A.** `invalidate=delete_before_write`, `fill_delay_ms=0`, `write_delay_ms=200`. Write the script
   yourself (spec: start the PUT in the background; after 50 ms issue a `GET`; `wait`; issue another `GET`; compare with
   the DB) and run 50 trials.
3. **Race C.** `invalidate=update_cache`, `write_delay_ms=20` (delay between the DB commit and the cache `SET`),
   `fill_delay_ms=0`. Per trial issue four concurrent PUTs with different `price_cents` (111, 222, 333, 444), `wait`,
   compare cache with DB. 100 trials. Record the stale fraction.
4. **Race E (lost invalidation).** `invalidate=delete_after_write`. Warm `product:9`. `docker compose -f infra/compose/redis.yml stop redis`;
   `curl -X PUT localhost:8090/products/9 -H 'Content-Type: application/json' -d '{"price_cents":424242}'` (must still return `200`,
   and `invalidation_failures_total` must increment); `docker compose -f infra/compose/redis.yml start redis`
   (the compose file enables the append-only log, so keys survive the restart). `GET` shows the old price until TTL.
5. **Fix 1: TTL as the bound.** Set `ttl_seconds=10` and show that the stale entries from tasks 1-4 disappear within 10 s
   (plus jitter). Write down the maximum staleness you are now promising.
6. **Fix 2: versioned writes.** Implement `invalidate=versioned`: the writer, after the DB commit, writes a
   **tombstone with the new version** (TTL 5 s, longer than the 300 ms fill delay) instead of deleting; a filler
   carries the version it read from the DB (`version` column) and does a compare-and-set (the README's Lua script, or any
   atomic equivalent) that succeeds only if the cached version is absent-or-lower **and** is not a tombstone with a
   higher version. Readers treat a tombstone as a miss. Rerun tasks 1, 2 and 3: stale count must be 0/50, 0/50 and
   0/100.
7. **Fix 3 (optional): delayed double delete.** Add `double_delete_ms=500` to `delete_after_write` and rerun task 1
   with `fill_delay_ms=300` (closes the window) and `fill_delay_ms=900` (does not). The window is a guess.
8. **Under load.** With `versioned`, run `sdm load http --path-file <(echo /products/7) --rps 500 --duration 60s` while a
   writer loop issues one PUT per second on id 7 for 60 s; afterwards `diff` the final cache value and DB row and
   report the number of GETs (sample 1 per second with a side loop) that returned a version lower than the last committed one
   (expected: a few, bounded by about one second of invalidation lag per write, never persistent).

**What to measure.** Stale fraction per race and per fix (n/trials); how long a stale entry persists (`TTL`);
`invalidation_failures_total`; for task 8, the maximum age of an observed stale read.

**Expected observations.**

* Task 1 (race B with a 300 ms fill delay and a write inside that window): 50/50 STALE. The interleaving is
  forced, so this is not a probability, it is a proof by construction that the "standard fix" is not enough. In
  production the window is milliseconds, so the stale rate is small but nonzero and grows with load and GC
  pauses.
* Task 2 (race A): 50/50 STALE, and the entry stays stale for the whole TTL.
* Task 3 (race C): a minority to a majority of trials stale, **timing-dependent (hardware- and runtime-dependent)**.
  Cache writes happen in an order unrelated to commit order; with four writers racing, anywhere from about 10% to
  80% of trials end with the cache disagreeing with the DB. It is never zero over 100 trials. (If you see 0, your
  writers are not actually concurrent: check that the four `curl`s overlap.)
* Task 4: stale until TTL, `invalidation_failures_total` = 1.
* After task 6: 0 stale in tasks 1, 2 and 3; the price returned is always the DB price.
  Cost: one extra tombstone write per update (about +0.2-1 ms on write latency) and an extra key lingering 5 s.
* Task 8: stale reads exist for tens to hundreds of milliseconds after each commit (invalidation lag), and none
  persist beyond that.

**Break it.** Make the versioned scheme fail on purpose: (a) switch the invalidation back to a plain `DEL` (no
tombstone) while keeping the CAS fill and rerun task 1: the stale count returns to 50/50, because deleting erases the
version that rejects the stale fill. (b) Let the tombstone TTL be shorter than the fill delay (`tombstone TTL 100 ms`, `fill_delay_ms=900`)
and observe the same failure. State in one sentence the inequality the tombstone TTL must satisfy.

**Reflection.**
1. Race B needs a reader to be paused between the DB read and the cache write for longer than a writer's
   update-plus-delete. List four real causes of such a pause.
2. Why does `update_cache` (race C) go wrong even with no failures at all, and why does deleting not?
3. Races D (replica-lag fill) is not in this lab. Which config of the lab would reproduce it and what would you point the fill at?
4. The versioned scheme gives ordering, not freshness. What does a reader see between the commit and the tombstone write?
5. With CDC or an outbox instead of in-request `DEL`, which of the five races disappears and which remains?

**Cleanup.** `rcli flushall`. To reset the data, `psqlx -c "TRUNCATE products"` and reload (0.1). Reset the service config
(`fill_delay_ms=0`, `write_delay_ms=0`).

---

## Lab 6: Hot key on a Redis Cluster

**Goal.** Show that sharding does not help a single hot key, measure the load skew per shard, and compare key
replication with a uniform baseline (L-8.3, L-11). Then fail the hot shard.

**Prerequisites.**

```sh
docker compose -f infra/compose/redis-cluster.yml up -d
until docker compose -f infra/compose/redis-cluster.yml exec -T rc1 redis-cli -p 7001 cluster info | grep -q cluster_state:ok; do sleep 2; done
RC() { docker compose -f infra/compose/redis-cluster.yml exec -T rc1 "$@"; }
RC redis-cli -p 7001 cluster nodes | awk '{print $2, $3}'     # note which three are masters
```
Clients must run inside the Docker network (the cluster announces internal addresses), so every
`redis-benchmark`/`redis-cli` below runs through `RC`. The `redis-benchmark` tool ships in the Redis image. With
`-r N` its keys are `key:` followed by a 12-digit zero-padded integer drawn uniformly from `[0, N)`; without `-r`
every request uses one single fixed key (that is how this lab makes a hot key; you identify its shard from the
per-primary command deltas).

A per-primary command counter helper (`total_commands_processed` includes your own `INFO`, so ignore a delta of a
few):

```sh
primaries() { RC redis-cli -p 7001 cluster nodes | awk '/master/ {split($2,a,"@"); print a[1]}'; }   # ip:port
ops() { for hp in $(primaries); do echo "$hp $(RC redis-cli -h ${hp%:*} -p ${hp#*:} info stats | tr -d '\r' | awk -F: '$1=="total_commands_processed"{print $2}')"; done; }
```

**Tasks.**

1. Populate: `RC redis-benchmark -p 7001 --cluster -t set -n 200000 -r 100000 -d 256 -q`.
2. **Uniform baseline.** `ops > $W/u0; RC redis-benchmark -p 7001 --cluster -t get -n 1000000 -r 100000 -c 50 --threads 4 -q; ops > $W/u1`.
   Compute each primary's share of the delta.
3. **One hot key.** Same, **without** `-r` (every request reads the same key). Compute shares and throughput.
4. **Key replication.** Emulate `k#0..k#7` with `-r 8` (eight distinct keys; the benchmark picks one at random per
   request). Compute shares. Then `-r 64`.
5. **Predict before you run.** Compute the slots of `key:000000000000` ... `key:000000000007` (CRC16 of the key, mod 16384,
   or `RC redis-cli -p 7001 cluster keyslot key:000000000003`), map them to primaries using the slot ranges in
   `cluster nodes`, and predict the shares for task 4 **before** you run it. Identify the hot-key shard of task 3 from
   the per-primary deltas.
6. **Detect it.** `--hotkeys` needs an LFU policy. On each primary `<ip>:<port>` (from `primaries`) run
   `RC redis-cli -h <ip> -p <port> config set maxmemory-policy allkeys-lfu`; drive the hot key again for a few seconds
   with task 3's command; run `RC redis-cli -h <ip> -p <port> --hotkeys` against the hot-key shard (the hot key is
   listed with a high frequency counter) and `--bigkeys` against all three. Restore with `config set maxmemory-policy noeviction`
   on each primary.
7. **Quantify the L1 fix on paper.** For the hot key at the throughput you measured and 20 application instances with an
   in-process TTL of 1 s: Redis load for that key = 20 reads/s. Write the number and the staleness bound.

**What to measure.** Per-primary share of commands; total throughput (the `redis-benchmark` summary lines);
latency percentiles reported by `redis-benchmark`; hot-key detection output.

**Expected observations.**

* Uniform: each primary gets 33% +/- 3 points of the commands; throughput is the sum over three single-threaded
  servers: **(hardware-dependent)** 60k-300k requests/s in Docker on a laptop (the benchmark client can be the limit; raise `--threads`).
* One hot key: 100% of commands on one primary (the other two near 0, apart from cluster-bus and `INFO`),
  throughput capped near a single server's ceiling, typically 40-70% below the uniform run if the client was not the
  limit; p99 latency higher because all 50 connections queue on one thread.
* `-r 8` (computed with CRC16): keys 0-7 map to slots 13053, 8924, 4799, 670, 12921, 8792, 4667, 538. With the standard
  even split (0-5460, 5461-10922, 10923-16383) that is shard A (first range): keys 2, 3, 6, 7 (4 of 8); shard B: keys 1, 5
  (2 of 8); shard C: keys 0, 4 (2 of 8). Expected shares **50% / 25% / 25%**, so the hottest shard carries 50%, not
  33%. (Assumes the compose cluster uses the even `redis-cli --cluster create` split; verify with `cluster nodes`.)
* `-r 64`: all within about 33% +/- 6 points. Lesson: replication with a small R is lumpy; R should be several times the shard count.
* `--hotkeys` reports the hot key with a high `OBJECT FREQ` counter (near 255); `--bigkeys` reports small keys only.

**Break it.** Kill the primary that holds the hot key while `redis-benchmark ... -t get` (no `-r`) is running with `-n 3000000`:
`docker stop sdm-rcN` (find the container with `docker ps` and the IP in `cluster nodes`). Watch the benchmark report errors/`CLUSTERDOWN`/timeouts,
then recovery after the replica is promoted. Record the outage length: about `cluster-node-timeout` (5 s in this compose file)
plus election time, so **5-10 s**. After recovery the same single key's load is now on the promoted replica: failover
moved the hot spot, it did not remove it. Restart the container afterwards and check it rejoins as a replica.

**Reflection.**
1. Adding 3 more shards would change which of the numbers above? Which would stay the same?
2. For 100k ops/s on one key and a shard that handles 100k, you add L1 with TTL 1 s on 50 instances. What is the new
   load on the shard, and what did you pay?
3. Hash tags (`{product:42}:detail`) co-locate keys. How could that *create* a hot shard?
4. Why must the replicas be `READONLY` to share hot-key load, and what do you give up?

**Cleanup.** `docker compose -f infra/compose/redis-cluster.yml down -v`.

---

## Lab 7: Avalanche: synchronized vs jittered TTL

**Goal.** Show the expiry spike produced by identical TTLs on bulk-loaded data, the Redis cost of mass expiry,
and how jitter flattens it (L-7, L-8.4, L-11).

**Prerequisites.** `docker compose -f infra/compose/redis.yml up -d redis`; `rcli flushall`. A RESP generator so
`redis-cli --pipe` can load 100k keys in about a second (it would take minutes with one round trip per key):

```sh
resp() { awk '{printf "*%d\r\n", NF; for(i=1;i<=NF;i++) printf "$%d\r\n%s\r\n", length($i), $i}'; }
# usage: ... | resp | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
```

**Part A: Redis level (no service needed).**

1. **Synchronized.** Load 100,000 keys, TTL exactly 60 s, at once:
   ```sh
   awk 'BEGIN{for(i=1;i<=100000;i++) print "SET", "sync:" i, "payload" i, "EX", 60}' | resp \
     | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   ```
2. Sample once a second for 90 s the number of keys, expired keys so far, and Redis latency:
   ```sh
   for i in $(seq 90); do echo "$i $(rcli dbsize) $(rcli info stats | tr -d '\r' | awk -F: '$1=="expired_keys"{print $2}')"; sleep 1; done | tee $W/sync.txt
   ```
   In a second terminal run `docker compose -f infra/compose/redis.yml exec redis redis-cli --latency-history -i 1` for the same period
   and note the max latency in each 1 s window.
3. `rcli flushall`, then **jittered**: TTL uniform in [48, 72] s (60 +/- 20%), deterministic seed:
   ```sh
   awk 'BEGIN{srand(607); for(i=1;i<=100000;i++) print "SET", "jit:" i, "payload" i, "EX", 48+int(rand()*25)}' | resp \
     | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   ```
   and repeat step 2 (`$W/jit.txt`).
4. Compute the per-second expiry rate (difference of `expired_keys`) for each run, and the peak.

**Part B: end to end, with the service and an origin.** (Needs the lab service with `ORIGIN_URL`.)

5. Origin: `sdm backend --port 9100 --name origin &` with latency 20 ms, `max_concurrent` 100, `queue_len` 100
   (`curl -X POST localhost:9100/__admin/config -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":100,"queue_len":100}'`).
   Service: `mode=aside`, `ttl_seconds=30`, `ttl_jitter_pct=0`, `rcli flushall`. No warmup is needed: the hottest keys
   are all filled within the first fraction of a second of the run, so their expiry is synchronized from the start
   and, because each is refilled milliseconds after it expires, **stays** synchronized every cycle.
6. Replay a zipf trace over 20,000 ids at 3,000 rps for 150 s with `--interval 5s`, sampling origin `served` each second
   (`for i in $(seq 150); do curl -s localhost:9100/__admin/stats | jq .served; sleep 1; done > $W/served-sync.txt`):
   `sdm gen keys --count 600k --seed 6071 --keyspace 20k --dist zipf:1.0 --read-ratio 1.0 --no-header | OFFSET=1 keys2paths > $W/z20k.txt`
   (adjust `OFFSET` as in Lab 3). Then `rcli flushall`, set `ttl_jitter_pct=20`, repeat (`served-jit.txt`) and compare the
   per-second differences.

**What to measure.** Redis keys expiring per second and the 1-second max latency (Part A); origin requests per
second and client p99 per interval (Part B).

**Expected observations.**

* Synchronized: `dbsize` stays at 100,000 until t ~ 60 s (+/- 1), then falls to 0 within about 1-5 seconds (Redis
  expires keys lazily on access and with an active cycle that runs about 10 times a second; mass expiry means the
  cycle keeps repeating while more than ~25% of sampled keys are expired). Peak expiry rate 30k-100k keys/s. The
  `--latency-history` max in the expiry window is visibly higher than baseline: **(hardware-dependent)**
  baseline under 1 ms, window 2-30 ms.
* Jittered: keys expire from about t = 48 s to t = 72 s, a smooth ramp about 100,000/24 = 4,200 keys/s, no
  latency blip.
* Part B synchronized: with 3,000 rps over 20,000 zipf-1.0 keys, about 286 keys are read at least once a second
  (`3000 / (1.0 x H) >= 1` with `H = ln 20000 + 0.577 = 10.48`; their traffic share is about 61%). The steady-state origin
  rate with TTL 30 s is about 340 requests/s (`sum_i r_i / (1 + r_i x 30)`, computed from the Zipf probabilities). At t = 30 s,
  and again every 30 s, those ~290 head keys expire within a few milliseconds of each other and each is reloaded, plus about
  40 duplicate loads (misses that arrive during the 20 ms load: no coalescing in `aside` mode). Expect a
  one-second origin count of about 340 + 330 = 670, roughly **1.5-2.5x** the steady rate, repeating every 30 s
  (**hardware- and timing-dependent; the period is not**). Jittered (20%): the spike disappears: head keys redraw their
  TTL in [24, 36] s at every refill, so within a couple of cycles loads spread across a window of about 12 s.

**Break it.** Part B with a weak origin: `curl -X POST localhost:9100/__admin/config -d '{"latency_ms":{"dist":"const","mean":200},"max_concurrent":20,"queue_len":20}'`
and `ttl_jitter_pct=0`: the synchronized expiry (about 330 loads inside a fraction of a second) now exceeds the origin's
capacity (20 running + 20 queued = 40, each taking 200 ms), the client sees 503s and timeouts, and the hit
ratio recovers only as fast as the origin completes fills (a miniature version of the metastable failure in the README). Then set `ttl_jitter_pct=20` and
`origin_max_concurrent=30` (shed excess), rerun, and compare error rates.

**Reflection.**
1. A nightly warmup loads 5M keys in 5 minutes with TTL 3,600 s. When is the spike, how wide, and what rate
   does it have with and without 10% jitter?
2. Why does jitter not help a key read once an hour?
3. What does a mass expiry cost the Redis main thread, and what in `INFO` shows it?
4. Give two ways other than jitter to avoid the avalanche for a known hot set.

**Cleanup.** `rcli flushall`; `kill %1`.

---

## Lab 8: Memory sizing and eviction in Redis

**Goal.** Measure real bytes per cached entry, understand the gap between payload and footprint (allocator size
classes, key and metadata overhead), compare hash-per-object to key-per-field, and observe `maxmemory` eviction and
the `noeviction`/`volatile-*` trap (L-10, L-11).

**Prerequisites.** `docker compose -f infra/compose/redis.yml up -d redis`; the `resp` helper from Lab 7;
`rcli flushall; rcli config resetstat`. Metric helper:

```sh
mem() { rcli info memory | tr -d '\r' | awk -F: '$1~/^(used_memory|used_memory_rss|mem_fragmentation_ratio|maxmemory)$/{printf "%s=%s ", $1, $2} END{print ""}'; }
```

**Tasks.**

1. **Baseline.** `mem` on an empty instance (record `used_memory`, about 1 MB).
2. **Value-size sweep.** For each payload size in {100, 500, 1000, 2000, 2048, 3000} bytes load 20,000 keys named
   `p<size>:<i>`, TTL 3,600 s, and compute bytes per key = delta(`used_memory`) / 20,000 (flush between sizes):
   ```sh
   S=2000
   awk -v s=$S 'BEGIN{v=sprintf("%" s "s",""); gsub(/ /,"x",v); for(i=1;i<=20000;i++) print "SET", "p" s ":" i, v, "EX", 3600}' | resp \
     | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   ```
   Compare per-key overhead (bytes per key minus payload) to the README's "60-120 bytes" model; also `rcli memory usage p2000:1`.
3. **Fill to the limit.** `rcli flushall; rcli config resetstat`. With 2,000 B values and a TTL, load 150,000 keys (about
   300 MB of payload against the 256 MB `maxmemory` set in the compose file):
   ```sh
   awk 'BEGIN{v=sprintf("%2000s",""); gsub(/ /,"x",v); for(i=1;i<=150000;i++) print "SET", "k:" i, v, "EX", 3600}' | resp \
     | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   rcli dbsize; rcli info stats | tr -d '\r' | grep -E '^evicted_keys'; mem
   ```
   Then read all 150,000 keys back and compute the hit ratio from the `keyspace_hits` / `keyspace_misses` deltas:
   ```sh
   rcli info stats | tr -d '\r' | grep -E '^keyspace_(hits|misses)'
   awk 'BEGIN{for(i=1;i<=150000;i++) print "GET", "k:" i}' | resp | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   rcli info stats | tr -d '\r' | grep -E '^keyspace_(hits|misses)'
   ```
4. **Hash vs keys.** `flushall`. Store 200,000 small field values two ways: (a) 200,000 top-level keys `f:<i>` with
   a 20-byte value; (b) 10,000 hashes `h:<j>` of 20 fields `f0..f19` with 20-byte values. Compare `used_memory` after each
   (flush between them):
   ```sh
   awk 'BEGIN{v="vvvvvvvvvvvvvvvvvvvv"; for(i=1;i<=200000;i++) print "SET", "f:" i, v}' | resp | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   rcli flushall
   awk 'BEGIN{v="vvvvvvvvvvvvvvvvvvvv"; for(j=1;j<=10000;j++){ s="HSET h:" j; for(f=0;f<20;f++) s=s " f" f " " v; print s}}' | resp | docker compose -f infra/compose/redis.yml exec -T redis redis-cli --pipe
   ```
   Inspect `rcli object encoding h:1` (expect `listpack`). Then `rcli hset h:1 big $(awk 'BEGIN{s=sprintf("%100s",""); gsub(/ /,"y",s); print s}')`
   (a 100-byte value, above `hash-max-listpack-value`, 64 bytes by default) and check the encoding again (expect `hashtable`).
   Check your defaults with `rcli config get hash-max-listpack-*`.
5. **Model vs measurement.** Using Lab 3's measured payload size and the formula
   `maxmemory >= entries x (payload + overhead) x fragmentation`, compute the memory needed for 1M and for 20M
   products and the hit ratio that a 256 MB instance can achieve at s = 1.0 (use the README approximation).

**What to measure.** Bytes per key vs payload; fragmentation ratio; key count at `maxmemory`; `evicted_keys`;
the memory ratio hash/keys; encoding transitions.

**Expected observations.**

* Per-key overhead for string keys with TTL: roughly 80-160 bytes of Redis structures (dictionary entry, key string,
  value object header, expiry entry) **plus allocator rounding**. Redis uses jemalloc, whose size classes are not
  byte-granular (..., 1024, 1280, 1536, 1792, 2048, 2560, 3072, ...). A 2,000-byte payload (plus the 3-byte SDS header
  and terminator, 2,004 bytes) fits the 2,048-byte class, but a 2,048-byte payload needs 2,052 bytes and lands in the
  **2,560-byte class**. Expect bytes per key for the 2048 run to be about 500 bytes higher than for the 2000 run
  although the payload differs by 48 bytes; likewise 1000 (class 1024) against 1100 (class 1280). **(Allocator- and
  version-dependent; the shape, a step up at each class boundary, is the lesson. Verify on your build.)** Small
  payloads (100 B) show an overhead comparable to the payload itself.
* `mem_fragmentation_ratio` roughly 1.0-1.5 on a fresh instance (values below 1 mean the RSS accounting differs;
  very high ratios appear on tiny datasets, where the baseline RSS dominates).
* Fill to the limit: `used_memory` plateaus just under 256 MiB (268,435,456 bytes), `evicted_keys` starts growing after about
  `268,435,456 / (2,048 + ~110) = ~124k` entries for 2,000-byte payloads (expect 110k-128k keys in `dbsize`;
  for 2,048-byte payloads the figure would be about `268,435,456 / (2,560 + 110) = ~100k`), and reading back all
  150,000 keys gives a hit ratio of about `dbsize / 150000` (73-85%). Because eviction is sampled-LRU on keys that were
  all written once, which keys survive is essentially the most recently written ones.
* Hash vs keys: the hash layout uses roughly 2-5x less memory (order of 20-30 MB for the 200,000 top-level keys against
  6-12 MB for the 10,000 hashes), because per-key dictionary and object overhead is paid once per 20 fields instead of
  once per field.
* The encoding flips from `listpack` to `hashtable` when a field value exceeds 64 bytes (or the entry count exceeds
  128), and memory per field jumps for that hash.

**Break it.** (a) `rcli config set maxmemory-policy noeviction`, refill past the limit: writes fail with
`OOM command not allowed when used memory > 'maxmemory'`. Reads still work. (b) Set `volatile-lru` and write keys
**without** TTL (`SET k v`): the same OOM error although the instance is "an LRU cache"; set `allkeys-lru` and
it works. (c) While `docker compose -f infra/compose/redis.yml exec -T redis redis-benchmark -t get -n 300000 -c 20 -q` runs, block the
single command thread with a busy script (`rcli eval "for i=1,150000000 do end" 0`, adjust the count to about 1-3 s on
your machine; `DEBUG SLEEP` is disabled by default in Redis 7): the benchmark's max latency jumps to the stall length. Restore
`allkeys-lru` afterwards.

**Reflection.**
1. You plan 20M products x 1,300 B. Compute the instance size using the 1.3x fragmentation rule and `maxmemory <= 70% RAM`,
   and say how you would split it.
2. Why does a 1 MB value in a cache of 2 KB items distort LRU's byte hit ratio?
3. Where, in your measurements, is the cheapest memory saving: shorter keys, compression, hash packing, or dropping fields?
4. Why would you disable AOF and RDB for a pure cache, and what do you give up (see L-8.4)?

**Cleanup.** `rcli config set maxmemory-policy allkeys-lru; rcli flushall`.

---

## Lab 9: Penetration, negative caching and the Bloom filter

**Goal.** Measure how many requests for **nonexistent** keys reach the database, and which defence works against
which attack shape: negative caching (repeats), input validation (malformed ids), Bloom filter (random ids)
(L-8.2).

**Prerequisites.** Postgres (1M rows, ids 1..1,000,000) and Redis up; service with `PG_DSN`/`REDIS_ADDR`, `mode=aside`,
`negative_ttl_seconds=0`, `bloom=false`. Attack files:

```sh
# A: 500k uniformly random nonexistent ids in [10M, 20M): essentially no repeats
awk 'BEGIN{srand(609); for(i=0;i<500000;i++) print "/products/" int(10000000+rand()*10000000)}' > $W/attackA.txt
# B: a bot hammering 1,000 deleted ids (repeats); ids above the table's max
awk 'BEGIN{srand(6091); for(i=0;i<500000;i++) print "/products/" (2000000+int(rand()*1000))}' > $W/attackB.txt
# C: malformed ids
printf '/products/-1\n/products/0\n/products/abc\n/products/1e9\n/products/9999999999999999999999\n' > $W/attackC.txt
```
DB-call counter (reset first, read after):

```sql
SELECT pg_stat_statements_reset();
-- after the run:
SELECT calls FROM pg_stat_statements WHERE query ILIKE '%FROM products WHERE id%' ORDER BY calls DESC LIMIT 1;
```

**Tasks.**

1. **No defence, attack A.** `sdm load http --url http://localhost:8090 --path-file $W/attackA.txt --rps 2000 --duration 60s --warmup 5s --report json --out $W/a0.json`
   (the warmup requests also count at the DB, hence 65 s of traffic). Record DB `calls`, client p50/p99 and `status_counts` (all 404). Calls should be about equal to requests.
2. **Negative caching vs B.** `negative_ttl_seconds=0`, run B, record DB calls. Then `negative_ttl_seconds=30`, run B again
   (after `rcli flushall`), record calls. Distinct ids are 1,000, so the expected DB calls are about 1,000 (plus a
   few concurrent duplicates) per 30 s.
3. **Negative caching vs A.** `negative_ttl_seconds=30`, run A: show that negative caching does almost nothing against
   random ids (a repeat is unlikely: about 60,000 negative entries are live at any time at 2,000 rps x 30 s, drawn
   from 10M possible ids, so the hit chance per request is about 0.6%) while it fills Redis with useless keys
   (`rcli dbsize` rises to about 60,000 and `rcli info memory` grows by several MB).
4. **Bloom filter vs A.** Implement `bloom=true`: at startup read all ids (`SELECT id FROM products`) into a Bloom filter sized for
   1% false positives (about 9.6 bits per id, 7 hash functions: about 1.2 MB for 1M ids). Rerun A with
   `negative_ttl_seconds=0`. DB calls should be about 1% of requests (the false positives), 404s answered without any
   Redis/DB access (`X-Cache: bypass`). Measure the service's p99 for those 404s.
5. **Validation vs C.** All five paths must return `400` and cause 0 DB calls and 0 Redis calls. (Count Redis commands with
   `rcli info commandstats` before and after, or `rcli config resetstat` first.)
6. **Insert after the fact.** Insert a new product (`INSERT` with id 1000001 copied from row 1000000 with a new sku) after
   `negative_ttl_seconds=30` has cached its absence (request `/products/1000001` first). Show that it returns `404` for up to 30 s,
   and that with `bloom=true` it returns 404 forever until you add the id to the filter. Fix each: negative entries deleted on
   insert, Bloom filter updated on insert (inserts only add to a standard Bloom filter).
7. Full path: size the Bloom filter for 20M ids (about 24 MB at 1% false positives) and measure the build time at startup.

**What to measure.** DB calls per 1,000 requests for each defence; Redis `dbsize` growth (the memory cost of
negative entries); p99 of the 404 path; false-positive fraction of the Bloom filter (DB calls / requests).

**Expected observations.**

* A, no defence: DB calls about 100% of requests (about 130k for 2,000 rps x 65 s), p99 is the DB miss path.
* B without negative caching: about 130k DB calls. B with negative TTL 30 s: DB calls drop to about 2,000-3,000
  (1,000 distinct ids, reloaded once per 30 s window across about 2-3 windows, plus a few duplicates from concurrent first
  requests).
* A with negative TTL: DB calls still about 99% of requests (hit chance about 0.6%), Redis gains about 60,000 useless keys.
* A with Bloom: DB calls about 1% of requests (about 1,300 of 130k, the false positives), the other 404s answered
  without Redis or DB access, with a p99 close to bare service overhead.
* C: 0 DB calls, 0 cache calls.
* Task 6: absence is cached for up to `negative_ttl_seconds`, which is the **price of negative caching**: a bounded
  window of false 404s after creation.

**Break it.** Cache an error as a miss. With `negative_ttl_seconds=30`, a cold cache and a valid id (`/products/5`), run
`docker compose -f infra/compose/postgres.yml stop postgres`, request `/products/5` (expect `503`, not `404`), start Postgres again
and request it again immediately. If you get `404`, your service cached the error as "not found": fix it. Repeat with
`sdm proxy --listen :5440 --upstream localhost:5432 --admin :5441` between the service and Postgres (point `PG_DSN` at port 5440) and
`curl -X POST localhost:5441/faults -d '{"latency_ms":3000}'` (timeout instead of refusal) to test the timeout path; clear with
`curl -X DELETE localhost:5441/faults`.

**Reflection.**
1. Which defence would you deploy first against an unknown attack shape, and why can it be deployed per client?
2. A Bloom filter for 100M ids at 1% false positives is about 120 MB. When would you accept 10x that to lower the rate to 0.01%?
3. Why must the negative TTL be much shorter than the positive TTL?
4. The filter cannot delete. Product deletions happen weekly: how do you handle them?

**Cleanup.** `rcli flushall`; remove the inserted product (`DELETE FROM products WHERE id = 1000001`).

---

## Lab 10: Redis down and Redis slow: the graceful degradation ladder

**Goal.** Climb the ladder of L-8.4 one rung at a time and measure what each rung buys when Redis is down, slow
and then returns cold: (1) short cache timeout, (2) circuit breaker, (3) bounded origin concurrency, (4) serve
stale from L1, (5) load shedding.

**Prerequisites.**

```sh
docker compose -f infra/compose/redis.yml up -d redis
sdm backend --port 9100 --name origin &
curl -s -X POST localhost:9100/__admin/config -d '{"latency_ms":{"dist":"const","mean":20},"max_concurrent":40,"queue_len":40}'
sdm proxy --listen :6390 --upstream 127.0.0.1:6379 --admin :6391 &      # fault-injecting hop in front of Redis
```
The origin's capacity is `40 / 0.020 = 2,000` requests per second (a queue of 40 absorbs short bursts). Start the lab
service with `ORIGIN_URL=http://localhost:9100`, **`REDIS_ADDR=localhost:6390`** (through the proxy). Workload:

```sh
sdm gen keys --count 1m --seed 610 --keyspace 100k --dist zipf:1.0 --read-ratio 1.0 --no-header | OFFSET=1 keys2paths > $W/z100k.txt
run() { sdm load http --url http://localhost:8090 --path-file $W/z100k.txt --rps 3000 --duration 150s --warmup 20s \
          --timeout 2s --concurrency 512 --interval 5s --report json --out "$W/$1.json"; summ "$W/$1.json"; }
fault() { curl -s -X POST localhost:6391/faults -d "$1"; echo; }     # clear with: curl -s -X DELETE localhost:6391/faults
```
Offered load 3,000 rps exceeds the origin capacity (2,000), so the system **requires** the cache: at hit ratio
`h`, origin load is `(1-h) x 3000`; `h >= 0.67` is needed to keep it under 2,000; with zipf 1.0 over 100k keys
a full cache (everything fits) gives `h` near 1 after warmup.

**Tasks.** Each scenario is one `run` of 150 s (the first 20 s are warmup, excluded), with the fault applied at a
wall-clock offset of about 50 s after the start of the measurement and cleared at about 110 s (use a second terminal; note the
times).

1. **Baseline (no fault).** `mode=aside`, `cache_timeout_ms=1000`, `breaker=false`, `l1_entries=0`, `origin_max_concurrent=0`.
   Record p50, p99, error rate, origin `served` per second.
2. **Redis down, rung 0 (nothing).** Apply `fault '{"refuse":true}'` (connection refused: fails fast). Record the
   same metrics during the fault window. Then repeat with `fault '{"blackhole":true}'` (accepts and never answers: hangs)
   and `cache_timeout_ms=1000`.
3. **Rung 1: short timeout.** `cache_timeout_ms=25`. Repeat the blackhole scenario.
4. **Rung 2: breaker.** `breaker=true`. Repeat; record `breaker_state` over time (sample `/metrics` once a second)
   and the latency of requests while the breaker is open.
5. **Rung 3: bounded origin concurrency.** `origin_max_concurrent=40`. Repeat the refuse scenario; record 503s and
   the origin's `rejected` counter (should stay low because the service sheds before the origin does).
6. **Rung 4: L1 + stale.** `l1_entries=5000`, `l1_ttl_ms=2000`, `serve_stale=true` (stale allowed up to 120 s). Repeat; record
   success rate and the `stale` count.
7. **Rung 5: shed.** Shedding is the 503 + `Retry-After` of rung 3; verify its latency is under 5 ms
   (these requests must fail fast rather than queue).
8. **Slow Redis.** `fault '{"latency_ms":150}'` with each of: `cache_timeout_ms=1000, breaker=false`; then
   `cache_timeout_ms=25, breaker=true`. Compute the Little's-law in-flight requests in each case:
   `in_flight = rps x latency`.
9. **Cold return.** With everything enabled, apply `fault '{"refuse":true}'`, `rcli flushall` while the fault is on, then clear the
   fault: Redis returns **empty**. Record how long the hit ratio takes to return to 90% and the error rate during recovery.

**What to measure.** Per 5 s interval: p50/p99, share of 2xx, 5xx count, `dropped_client`; origin `served`,
`rejected`, `in_flight` and `queue_depth`; `breaker_state`; `cache_requests_total{result="stale"}`; `X-Cache` mix.

**Expected observations** (shape is firm; magnitudes **hardware-dependent**):

| Scenario | Latency during fault | Errors during fault | Origin |
|---|---|---|---|
| refuse, rung 0 | +0 ms (fails immediately), all requests go to the origin | 1,000 rps over capacity: about 33%+ 503/timeouts once the queue (40) fills | saturated at 2,000 served/s, `rejected` > 0 |
| blackhole, rung 0 | every request waits 1,000 ms for the timeout, then loads: p50 ~ 1 s, client concurrency (512) exhausted, `dropped_client` large | very high (timeouts) | initially starved, then saturated |
| blackhole, 25 ms timeout | every request pays +25 ms, then origin: p50 ~ 45-60 ms | origin overload errors as in refuse | saturated |
| + breaker | after about 5 failures breaker opens; latency back to origin latency (+ queue), no 25 ms tax; `breaker_state=1` for most of the window, probes every 2 s | origin overload errors remain | saturated |
| + bounded concurrency | errors are fast 503s (< 5 ms) rather than 2 s timeouts; p99 for successes bounded by `queue_len x 20 ms` | about 33% shed (same count, but cheap) | at capacity, `rejected` ~ 0 |
| + L1 and stale | the hot head (5,000 keys of 100k at zipf 1.0 hit about 75% of traffic statically; `(ln 5000 + 0.577) / (ln 100000 + 0.577) = 0.75`) is served from process memory, <1 ms; origin load drops to about `(1-0.75) x 3000 = 750` rps | near 0% | well under capacity |

* Slow Redis (+150 ms): unprotected: `in_flight = 3000 x 0.15 = 450` held connections, p50 ~ 150 ms, near the
  512 concurrency cap; protected (25 ms timeout + breaker): the breaker opens within a few requests, the service behaves as
  Redis-down.
* Cold return: even with Redis back, the origin (2,000/s) cannot carry the 3,000/s that the empty cache lets through;
  with bounded concurrency and stale-serving from L1 the system degrades but keeps serving; without them it can stay
  degraded until the load is reduced (hit ratio refills only as fast as the origin completes fills).
  Recovery time: tens of seconds to minutes. If you saw the sustained failure, you reproduced a **metastable failure**.

**Break it.** Lower the origin capacity so even the protected system cannot cope, `max_concurrent` 20, and apply the
refuse fault for 60 s at the **3,000 rps** offered load. Verify that the system sheds, does not collapse, and recovers within
about 30 s after the fault is removed. Then remove `origin_max_concurrent` and repeat, noting how recovery time
changes.

**Reflection.**
1. Why is a 25 ms timeout the right order of magnitude when the Redis p99 is 1 ms and the origin takes 20 ms?
2. A breaker opens after Redis hiccups. What traffic hits the origin at that moment, and which rung bounds it?
3. Serving stale for 120 s: which product requirements (price, stock) would make that unacceptable, and what would you do for them?
4. What load-shedding priorities would you apply (for example logged-in checkout over anonymous browse)?
5. Which rung would you skip if the origin capacity were 10x the offered load, and why must you still have it designed?

**Cleanup.** `kill %1 %2` (backend and proxy), stop the service, `docker compose -f infra/compose/redis.yml down -v`.

---

## Tool requests

Capabilities that would have made these labs easier and that do not exist in `tools/CONTRACT.md`. None of the labs
above depends on them.

1. `sdm gen trace --kind catalog`: documented path format (for example `/products/{id}`), `--zipf`/`--hotset` and `--burst`
   flags so a flash-sale spike can be built into one replayable trace instead of two concurrent `sdm load` runs.
2. `sdm sim cache`: a documented rule for `--capacity` together with `--sweep`; policies `tinylfu`/`w-tinylfu` and an
   offline `belady` bound; a `--ttl` option so TTL expiry can be simulated; a per-window hit-ratio series.
3. `sdm load http`: record a response header (for example `X-Cache`) as a label so latency can be reported per label
   (hit vs miss) without separate runs; per-status-class counts in the interval series.
4. `sdm load redis`: a Redis RESP load generator (GET/SET mix with a key trace from `gen keys`) so the Redis-only
   labs need not depend on `redis-benchmark`.
5. `sdm gen keys`: `--scan-fraction F` to interleave never-repeating keys, and `--drift` to shift popularity partway
   through a trace.
6. `sdm util topk FILE --column N`: key frequency table with top-K shares (replaces the `sort | uniq -c` pipeline in Lab 1).
7. `sdm backend`: an optional `/products/{id}` endpoint with a mutable in-memory store and a `version` field, so
   caching labs can run without Postgres.
8. `infra/scripts/`: a `load-products.sh` that wraps the 0.1 load recipe.
