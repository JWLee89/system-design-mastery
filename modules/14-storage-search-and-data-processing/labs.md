# Module 14 labs: Storage, search, streaming and batch building blocks

Ten labs. Labs 1-6 follow the numbering in the lesson (`README.md`, section 16); labs 7-10 add batch idempotency, CDC slot
hazards, a cost and durability estimator, and the "rebuild the serving store" drill. Labs are independent after the common
setup, except Lab 4 and Lab 7 which share generated event files.

Every lab has a falsifiable expectation and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, disk
and Docker VM size; check shapes and ratios, then record your exact values in a lab notebook (date, git SHA, commands, seeds,
raw numbers, verdict). Each lab has a **quick path** (minutes, small disk) and a **full path** (the lesson's scale; Docker VM
with 6 GB RAM and about 20 GB free disk).

Language policy: everything is shell, SQL, HTTP and `sdm`. Labs 5 and 6 ask you to implement small structures in any language
you like; the Rust versions in lesson sections 12.1-12.6 are reference implementations you may read after your first attempt.

---

## 0. Common setup (do once)

```sh
# From the repo root.
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
sdm gen events --count 3 --seed 1                      # smoke test

mkdir -p work/m14 && cd work/m14                       # all generated files go here (git-ignored scratch space)
```

Stacks used (from `infra/README.md`): `minio.yml` (9000, console 9001), `clickhouse.yml` (HTTP 8123, native 9100 on the host,
user/password/db `app`), `elasticsearch.yml` (9200, 1 GB heap, security off), `postgres.yml` (5432, `app`/`app`/`app`),
`kafka.yml` (Redpanda, 9092), `redis.yml` (6379). Start only what the current lab needs; stop it in Cleanup.

Helpers used by several labs (paste into your shell):

```sh
ch()  { docker compose -f ../../infra/compose/clickhouse.yml exec -T clickhouse clickhouse-client --user app --password app -d app "$@"; }
pg()  { docker compose -f ../../infra/compose/postgres.yml   exec -T postgres  psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
es()  { curl -s -H 'Content-Type: application/json' "http://localhost:9200/$1" "${@:2}"; }
```

---

## Lab 1: Object storage with MinIO: multipart, resume, presigned URLs

### Goal

Exercise the S3 semantics of lesson section 3 on a real S3-compatible server: compute part sizes, upload a large object in
parts, kill the client mid-upload and resume from `ListParts`, then test presigned URLs for expiry and tampering.

### Setup

```sh
docker compose -f ../../infra/compose/minio.yml up -d --wait
# The AWS CLI in a container. host.docker.internal resolves from the container and (Docker Desktop) from the host, so
# the signed Host header is identical in both places.
s3() { docker run --rm -v "$PWD":/work -w /work -e AWS_ACCESS_KEY_ID=minioadmin -e AWS_SECRET_ACCESS_KEY=minioadmin \
       -e AWS_DEFAULT_REGION=us-east-1 amazon/aws-cli --endpoint-url http://host.docker.internal:9000 "$@"; }
s3 s3 mb s3://lab1
# Test objects: quick path 256 MiB; full path 2 GiB.
head -c 256m /dev/urandom > big.bin      # (macOS: head -c 268435456 /dev/urandom > big.bin)
shasum -a 256 big.bin | tee big.sha256
```

If `host.docker.internal` does not resolve from your host shell, add `127.0.0.1 host.docker.internal` to `/etc/hosts`, or run
the AWS CLI natively with `--endpoint-url http://localhost:9000`.

### Tasks

1. **Part-size arithmetic first (no commands).** For 256 MiB, 100 GiB and 5 TiB objects, compute `part_size = max(5 MiB,
   ceil(size / 10000))` and the number of parts. Predict the number of requests (create + parts + complete).
2. **Manual multipart.** Split `big.bin` into 16 MiB parts (`split -b 16m big.bin part_`), run `s3api create-multipart-upload`,
   upload parts 1..N with `s3api upload-part --part-number k --upload-id ID --body part_xx`, record each ETag, then
   `complete-multipart-upload` with a JSON list of `{PartNumber, ETag}`. Download with `s3 cp` and compare SHA-256.
3. **Kill and resume.** Start a second multipart upload, upload only the first 8 parts in a loop, then `kill -9` the loop (or
   Ctrl-C). Run `s3api list-multipart-uploads` and `s3api list-parts`; upload only the missing parts; complete. Confirm the
   final checksum.
4. **Invisible cost.** Start a third upload, upload 4 parts, abandon it. Show that `s3 ls` does not list the object while
   `list-multipart-uploads` does, and find the stored bytes in the MinIO console (http://localhost:9001, user and password
   `minioadmin`) or `docker exec sdm-minio du -sh /data`. Abort it with `abort-multipart-upload` and confirm the space returns.
5. **Presigned GET.** `s3 presign s3://lab1/big.bin --expires-in 10`. Fetch with `curl -sI URL` immediately (expect 200), wait
   12 s and fetch again.
6. **Tamper tests.** Against a fresh presigned URL: change one character of the key in the path; change `X-Amz-Expires` to a
   larger value; strip the signature; replace the method (`curl -X PUT`). Record each status code and error body.
7. **Presigned PUT with a size lie.** Generate a presigned PUT, then upload a file 10x larger than you "declared". Show the
   store accepts it, and write down the two mitigations from lesson 3.2 (POST policy `content-length-range`, or verify after
   the fact and delete).

### What to measure

Wall-clock of single PUT versus 16 MiB parts uploaded 1, 4 and 8 in parallel (`xargs -P`); status code and error code for each
presigned failure; bytes retained by the abandoned upload; ETag of the multipart object versus SHA-256 (they differ).

### Expected observations

* Part counts: 256 MiB needs `ceil(256 MiB / 10,000)` = 26.8 KiB per part, far below the 5 MiB floor, so the floor wins and
  the object has 52 parts (at 5 MiB; 16 parts at 16 MiB). 100 GiB at 5 MiB would need 20,480 parts, over the 10,000 cap, so
  the part size must be at least 10.24 MiB (using 16 MiB gives 6,400 parts). 5 TiB needs parts of at least about 524 MiB
  (5 TiB / 10,000 = 524.3 MiB).
* Parallelism helps until your Docker VM disk or CPU saturates: 4 parallel parts is typically 2-3x a single stream on a
  laptop (hardware-dependent); beyond 8 the gain flattens.
* The multipart ETag has the form `hex-N` (N = part count) and is not the MD5 or SHA-256 of the file.
* Resume works: the second `complete` succeeds with parts uploaded by different processes at different times.
* Presigned GET: 200 before expiry, 403 (`AccessDenied` / expired request) after. Tampered key, expiry or signature: 403
  `SignatureDoesNotMatch`. A GET-signed URL used with PUT: 403.
* The oversized PUT succeeds (the signature does not bind body length).

### Break it

Corrupt a part on the way up: save part 3 to `part_corrupt` with one flipped byte (`printf '\xff' | dd of=part_corrupt bs=1
seek=1000 conv=notrunc`), upload it as part 3, complete the upload and compare checksums. The upload succeeds and the object
is silently wrong, unless you sent `--content-md5` per part or verify SHA-256 at the end. Then redo the part with
`--content-md5 $(openssl dgst -md5 -binary part_03 | base64)` and show a corrupted body is rejected (`BadDigest`).

### Reflection

1. Why must the API server, not the client, choose the object key? 2. What would you store in your database to make the upload
resumable across client restarts? 3. A lifecycle rule aborts incomplete uploads after 7 days; what is the user-visible
consequence for a client that resumes after 8 days? 4. Why is a multipart ETag unsuitable as a dedup key?

### Cleanup

`docker compose -f ../../infra/compose/minio.yml down -v; rm -f part_* big.bin`

---

## Lab 2: ClickHouse versus Postgres on the same clickstream

### Goal

Measure why a columnar engine wins on scan-and-aggregate, tie each timing to bytes or granules read, and show that `ORDER BY`
is the main design lever. Then break inserts with "too many parts".

### Setup

Quick path 10M events (about 1 GB CSV); full path 100M (about 10 GB CSV, give Docker 6 GB RAM).

```sh
docker compose -f ../../infra/compose/clickhouse.yml up -d --wait
docker compose -f ../../infra/compose/postgres.yml   up -d --wait
N=10m        # full path: N=100m
sdm gen events --count $N --seed 14 --rate-per-sec 2000 --out events.csv --no-header
wc -l events.csv; ls -lh events.csv
```

At 2,000 events/s, 10M events span about 83 minutes; 100M spans about 13.9 hours. Adjust `--rate-per-sec 200` if you want
multi-day spans so that daily partitioning is meaningful (100M at 200/s is about 5.8 days).

ClickHouse tables (three physical layouts of the same data):

```sh
ch -n <<'SQL'
CREATE TABLE events_ts (ts DateTime64(3), user_id UInt32, session_id String, event_type LowCardinality(String),
  page String, device LowCardinality(String), country LowCardinality(String), latency_ms UInt32)
ENGINE = MergeTree ORDER BY ts;

CREATE TABLE events_type_hour (ts DateTime64(3), user_id UInt32, session_id String, event_type LowCardinality(String),
  page String, device LowCardinality(String), country LowCardinality(String), latency_ms UInt32)
ENGINE = MergeTree PARTITION BY toDate(ts) ORDER BY (event_type, toStartOfHour(ts), user_id);

CREATE TABLE events_user (ts DateTime64(3), user_id UInt32, session_id String, event_type LowCardinality(String),
  page String, device LowCardinality(String), country LowCardinality(String), latency_ms UInt32)
ENGINE = MergeTree ORDER BY (user_id, ts);
SQL
for t in events_ts events_type_hour events_user; do
  ( time ch --date_time_input_format=best_effort -q "INSERT INTO $t FORMAT CSV" < events.csv ) 2>&1 | grep real
done
```

Postgres (heap, with the indexes a sensible DBA would add):

```sh
pg <<'SQL'
CREATE TABLE events (ts timestamptz, user_id int, session_id text, event_type text, page text, device text,
                     country text, latency_ms int);
SQL
time pg -c "\copy events FROM STDIN WITH (FORMAT csv)" < events.csv
pg <<'SQL'
CREATE INDEX ON events (ts);
CREATE INDEX ON events (user_id);
VACUUM ANALYZE events;
SELECT pg_size_pretty(pg_table_size('events')) AS heap, pg_size_pretty(pg_indexes_size('events')) AS indexes;
SQL
```

If your `sdm gen events` user column is not `int`-sized for your count, widen the type; do not change the generator.

### Tasks

Define "the last hour" as the hour ending at `max(ts)` so that results are stable. Run each query 3 times (first is cold-ish);
record the median of runs 2-3.

* **Q1** average `latency_ms` by `country` over the last hour.
* **Q2** `count(DISTINCT user_id)` per `country` over the whole table (ClickHouse: `uniqExact`, then `uniq` and compare).
* **Q3** top 10 `page` by count where `event_type = 'purchase'`.
* **Q4** all events for one `user_id` (a point-ish lookup, `LIMIT 100`).

1. Run Q1-Q4 on Postgres and on each ClickHouse layout. For ClickHouse use `ch --time -q "..."` and read rows and bytes from
   `SELECT read_rows, formatReadableSize(read_bytes) FROM system.query_log WHERE type='QueryFinish' ORDER BY event_time DESC LIMIT 4`.
2. `EXPLAIN indexes = 1 SELECT ...` for Q1 and Q3 on each layout; write down "granules selected / total".
3. Compare on-disk sizes: `SELECT table, formatReadableSize(sum(data_compressed_bytes)), formatReadableSize(sum(data_uncompressed_bytes)),
   sum(rows) FROM system.parts WHERE active GROUP BY table` against the Postgres heap plus indexes and the CSV.
4. Add a rollup: `CREATE MATERIALIZED VIEW ... ENGINE = AggregatingMergeTree` keyed by `(toStartOfMinute(ts), country)` with
   `avgState(latency_ms)` and `uniqState(user_id)`; backfill it with `INSERT ... SELECT`, then run Q1 against the rollup
   with `avgMerge`.
5. Export to Parquet: `ch -q "SELECT * FROM events_type_hour INTO OUTFILE '/tmp/e.parquet' FORMAT Parquet"`, then
   `docker cp sdm-clickhouse:/tmp/e.parquet .` and compare size with CSV and the ClickHouse on-disk size.

### What to measure

Median latency per query and engine; rows and bytes read; granules read; compressed size per layout; insert throughput
(rows/s) for each load; Parquet size.

### Expected observations (hardware-dependent; look at ratios)

* Q1 and Q2: ClickHouse 20-500x faster than Postgres at 10M rows (tens of ms against seconds); the gap widens at 100M because
  Postgres reads the full heap (about 1.5-2 GB at 10M rows, 15-20 GB at 100M) while ClickHouse reads three compressed columns.
* `events_type_hour` beats `events_ts` on Q3 (the `event_type` prefix prunes granules) but loses to it on a pure time-range
  query without an `event_type` predicate by a small margin; `events_user` wins Q4 by 10-100x and loses Q1 (full scan).
* Q4 on Postgres with a `user_id` index is fast (ms) and ClickHouse's best layout is the same order of magnitude: columnar
  engines are not point-lookup engines, but a sparse index on the sort key is enough for occasional lookups.
* `uniq` is 2-10x faster than `uniqExact` with error under about 2%.
* Compressed ClickHouse storage is 5-15x smaller than the CSV, 3-8x smaller than the Postgres heap plus indexes.
* Rollup query: 100-1,000x faster than Q1 on the raw table.
* Parquet with default compression lands between ClickHouse's size and CSV's; sort order inside the file affects size.

### Break it

(a) **Too many parts.** Create `events_tiny` (same schema, `ORDER BY ts`) with `SETTINGS parts_to_throw_insert = 100`
(the production default is much higher; lowering it lets you see the error quickly). Run `SYSTEM STOP MERGES events_tiny`, then
insert 1,000 rows one at a time in a shell loop (`head -n k events.csv | tail -n 1 | ch ... INSERT`). Observe the error
`Too many parts` and `SELECT count() FROM system.parts WHERE table='events_tiny' AND active`. Run `SYSTEM START MERGES`, wait,
and watch the part count fall. Repeat with one 1,000-row insert and compare insert time (about 100-1,000x less wall time).
(b) **Bad sort key.** Drop the time column from `ORDER BY` of a copy and rerun Q1: show granules read rises to nearly 100%.

### Reflection

1. Which layout would you pick if dashboards filter by `event_type` and time 90% of the time, and by `user_id` 10%? What
about a projection or a second table? 2. Why does `LowCardinality(String)` change both size and speed? 3. At what row count
does your Postgres Q1 stop being acceptable to you, and what Postgres-side fixes (partitioning, BRIN, parallel query) would
you try before adopting ClickHouse? 4. What would happen to the rollup if events arrived late by a day?

### Cleanup

`docker compose -f ../../infra/compose/clickhouse.yml down -v; docker compose -f ../../infra/compose/postgres.yml down -v`

---

## Lab 3: Elasticsearch: analyzers, BM25, shards and zero-result rate

### Goal

Index a generated catalog, then measure how analyzer choice, BM25 parameters and shard count change relevance and latency.

### Setup

Quick path 500k products and the default 1 GB heap; full path 5M products (raise `ES_JAVA_OPTS` to `-Xms4g -Xmx4g` in a
local copy of the compose file, and expect 10+ GB on disk and 20-40 minutes of indexing).

```sh
docker compose -f ../../infra/compose/elasticsearch.yml up -d --wait
sdm gen products --count 500k --seed 31 --format ndjson --out products.ndjson
# Turn NDJSON into the _bulk format; the document id is the product id so reindexing is idempotent.
awk '{ match($0, /"id":[0-9]+/); id=substr($0, RSTART+5, RLENGTH-5); print "{\"index\":{\"_id\":" id "}}"; print }' \
    products.ndjson > bulk.ndjson
split -l 20000 bulk.ndjson bulk_      # 10,000 docs per request (2 lines each)
```

Index template with two title fields analyzed differently, and a parameterizable shard count:

```sh
mk() { # usage: mk NAME SHARDS [B] [K1]
  es "$1" -X PUT -d '{
   "settings": {"number_of_shards": '"$2"', "number_of_replicas": 0, "refresh_interval": "-1",
     "similarity": {"bm": {"type": "BM25", "b": '"${3:-0.75}"', "k1": '"${4:-1.2}"'}}},
   "mappings": {"properties": {
     "title":  {"type": "text", "analyzer": "english", "similarity": "bm",
                "fields": {"raw": {"type": "text", "analyzer": "standard", "similarity": "bm"}}},
     "category": {"type": "keyword"}, "price_cents": {"type": "long"}, "sku": {"type": "keyword"}}}}'; }
load() { for f in bulk_*; do curl -s -H 'Content-Type: application/x-ndjson' -X POST "localhost:9200/$1/_bulk" --data-binary @$f | head -c 0; done
         es "$1/_refresh" -X POST >/dev/null; es "$1/_count"; }
```

### Tasks

1. **Bulk speed and refresh.** `mk p1 1`; time `load p1` with `refresh_interval: -1` (as above). Then create `p1b` with
   `refresh_interval` left at the default 1s (remove that line) and time the same load. Record docs/s for both.
2. **NRT visibility.** On `p1` set `refresh_interval` to `5s`; index one new document with a unique token; search for it
   immediately, then every 500 ms until found. Record the delay. Repeat with `?refresh=wait_for`.
3. **Analyzer comparison.** `es p1/_analyze -d '{"analyzer":"english","text":"Running shoes for runners"}'` versus `standard`.
   Pick 20 queries from the catalog vocabulary in singular and plural, tense variants and typos (for example `runner`,
   `running`, `canvass`). For each query compute hits on `title` (english) versus `title.raw` (standard). Count zero-result
   queries per field. Add `fuzziness: AUTO` and recount.
4. **BM25 parameters.** Create `pb0` (`b=0`) and `pb1` (`b=1`) by `mk`, load both. For a 2-term query where one matching title
   is much longer than another, list the top 5 and `_explain` the first hit. Describe how rank order changes.
5. **Shards.** Create `s1`, `s5`, `s20` (1, 5 and 20 primary shards) from the same data. Fire the same 5,000-query mix with the
   load generator (below) at a fixed 200 rps for 60 s and compare p50 and p99. Record `_cat/shards` sizes.
6. **Deep pagination.** Query `from=9990,size=10` (allowed) versus `from=10000,size=10` (error) and then `search_after`.
   Time each.

Query load (the body is fixed; to vary terms, generate a path-file for GET queries with `q=`):

```sh
for w in running shoes canvas titanium shelf silent sleek mouse; do echo "/s5/_search?q=title:$w&size=10"; done > paths.txt
sdm load http --url http://localhost:9200 --path-file paths.txt --rps 200 --duration 60s --warmup 5s --report text
```

### What to measure

Indexing docs/s per refresh setting; time-to-searchable; zero-result rate per analyzer; top-5 ordering under `b`; p50/p99 per
shard count; segment count (`_cat/segments`) before and after `_forcemerge?max_num_segments=1`.

### Expected observations

* Bulk indexing with refresh disabled is 1.2-3x faster than with 1s refresh on the same hardware; `refresh_interval: -1`
  plus a final refresh is the standard bulk-load recipe.
* A newly indexed document is not found until the next refresh (up to the configured interval); `wait_for` blocks until then.
* The `english` analyzer returns more hits than `standard` for plural and tense variants (recall up, 10-40% fewer zero-result
  queries on that mix); `fuzziness: AUTO` rescues most single-typo queries at 2-10x the latency of the plain query.
* `b=0` favors long titles that repeat terms; `b=1` favors short ones. For a catalog with short titles the order changes only in
  ties and near-ties; do not over-read a handful of examples (lesson 7.2).
* On one small node more shards do not help and mostly hurt: p99 at 20 shards is 1.5-4x that at 1 shard because the
  coordinator merges 20 partial results (hardware-dependent). Shard count only pays when shards sit on different machines.
* `from=10000` fails with `Result window is too large` (`index.max_result_window`, default 10,000); `search_after` has flat cost.
* Force merge to one segment lowers latency measurably (10-40%) on a static index.

### Break it

Over-shard: create `s200` with 200 primary shards, 0 replicas, load the same 500k documents. Compare heap used
(`_nodes/stats/jvm`), cluster-state size, search p99 and the time `_cluster/health?wait_for_status=green` takes after a
container restart (`docker restart sdm-elasticsearch`). Then do the opposite break: set `number_of_replicas: 1` on `s5` and
note the cluster goes `yellow` on a single node, and explain why (replica cannot be placed beside its primary).

### Reflection

1. Which analyzer would you use for autocomplete, and why must index and query analyzers differ there? 2. Why can you not
change `number_of_shards` on `p1` in place? 3. Your product index lags the database by 30 s; list three places the delay can
come from. 4. What is your zero-result rate target, and what fallback queries would you chain?

### Cleanup

`docker compose -f ../../infra/compose/elasticsearch.yml down -v; rm -f bulk_* bulk.ndjson`

---

## Lab 4: Stream windowing with late events (watermark sweep)

### Goal

Quantify the lateness trade-off: for a fixed disorder model, sweep the allowed lateness and measure late-drop rate against
result delay, using the batch (event-time) truth as the oracle. Test correction versus drop.

### Setup

No containers needed (a Kafka variant is in Stretch). Reproducible files; the windower is 12 lines of awk.

```sh
sdm gen events --count 600k --seed 7 --rate-per-sec 1000 --no-header --out ev.csv        # 10 minutes of event time
# Disorder model: 99% of events delayed by Exp(mean 2 s); 1% delayed uniformly 0-120 s. Arrival order = event time + delay.
# (Assumes all timestamps are on the same day as the first; true for under 24 h of events.)
awk -F, -v seed=7 'BEGIN{srand(seed)} {t=$1;
  ms=(substr(t,12,2)*3600+substr(t,15,2)*60+substr(t,18,2))*1000+substr(t,21,3);
  d=(rand()<0.01) ? rand()*120000 : -log(1-rand())*2000;
  printf "%d,%d,%s\n", ms+d, ms, $0}' ev.csv | sort -t, -k1,1n -s | cut -d, -f2- > arr.csv     # column 1 = event time (ms)
cat > win.awk <<'EOF'
# awk -F, -v size=60000 -v lateness=5000 -f win.awk arr.csv   -> stdout: window_start_ms,count ; stderr: late count
{ ts=$1; start=ts-ts%size; if (ts>max) max=ts; wm=max-lateness
  if (start+size<=wm) { late++; next }          # window already finalized: late event, routed to side output
  cnt[start]++
  for (s in cnt) if (s+size<=wm) { print s","cnt[s]; delete cnt[s] } }
END { for (s in cnt) print s","cnt[s]; print "late=" late+0 > "/dev/stderr" }
EOF
# Truth: per-minute counts by event time, from the original file.
awk -F, '{t=$1; ms=(substr(t,12,2)*3600+substr(t,15,2)*60+substr(t,18,2))*1000+substr(t,21,3); c[ms-ms%60000]++}
         END{for(s in c) print s","c[s]}' ev.csv | sort -n > truth.csv
```

### Tasks

1. For each lateness in `0 1000 5000 30000 120000` ms run the windower, then `sort -n` its output and diff it against
   `truth.csv`. Record: late-event count and fraction, number of windows whose count differs from truth, the largest per-window
   relative error, total of counts (emitted + late) which must equal 600,000.
2. Compute the **result delay** analytically: a window `[s, s+size)` is emitted when the watermark passes `s+size`; with
   lateness `L` the minimum delay after the window ends is `L` of event time. Verify against the arrival file by recording, for
   each emitted window, the arrival index at which it was emitted versus the arrival index of the first event with time
   `>= s+size`.
3. **Correction path.** Modify `win.awk` so late events are not dropped: when a late event arrives, print a correction line
   `s,count_delta` (or keep a final per-window total). Sum emitted counts plus corrections and show they equal truth exactly,
   for `lateness=0`. State what the sink needs to support (upserts keyed by window start).
4. **Sliding windows.** Change to a 60 s window sliding every 10 s. Measure state held (maximum number of open windows) and
   compare with the tumbling run. The ratio should be about size/slide = 6.
5. **Processing-time counting.** Count per-minute using arrival order instead of event time (a window per 60,000 events,
   since the arrival rate is 1,000/s). Compare with truth and describe the error.

### What to measure

Late fraction, windows wrong, maximum relative error, delay, open windows, per lateness setting; plot lateness against late
fraction (any plotting tool, or a table).

### Expected observations

* Late fraction falls monotonically (reference run, seed 7: 23,626 late = 3.9% at `L=0`; 5,236 = 0.87% at 5 s; 2,640 = 0.44% at
  30 s; 0 at 120 s). The 1% tail of up-to-120 s delays is what you are paying for.
* At `L=120000` every window matches truth exactly but each result is 2 minutes late. At `L=0` nearly every window (10 of the 11)
  is wrong, by up to about 4% of its count; at 5 s up to about 1%; at 30 s up to about 0.5%. There are only 11 windows, so
  judge by the total late fraction as well.
* The curve has a knee: going from 5 s to 30 s of lateness removes most of the remaining error; going from 30 s to 120 s buys
  little for 4x the delay. The 1% straggler tail is best handled by the correction path or batch repair.
* Sliding windows hold about 6x the open state.
* Processing-time counts are exactly 60,000 per window by construction: they hide the truth entirely, which is the point.

### Break it

Inject a backlog: take `arr.csv` and move the rows of event-minutes 4-6 to the end of the file, as if a consumer had been down
and then replayed them (for example with `sed -n` pieces concatenated). Run with `L=5000`. The watermark (max event time seen)
has already advanced past minute 10, never moves backward, so the replayed events are all behind it and dropped in bulk. Then
use a per-key (per-partition) watermark simulation in which the minimum across partitions drives the watermark, and note the
cost (the slowest partition holds all windows open).

### Reflection

1. Who is the consumer of the result and what lateness do they tolerate? 2. Why is dropping late data without counting it a
production bug? 3. How would you reconcile this stream with a nightly batch, and what tolerance would you assert? 4. What
changes if event timestamps come from phones with skewed clocks?

### Cleanup

`rm -f ev.csv arr.csv truth.csv out_*.csv`

---

## Lab 5: Bloom filter, HyperLogLog and count-min at scale

### Goal

Validate the sizing formulas and error bounds of lesson 11.2 on 10M (quick) to 100M (full) keys, and measure memory and speed.

### Setup

```sh
N=10m                        # full path: 100m
sdm gen keys --count $N --seed 5 --keyspace 50m --dist uniform --read-ratio 0.5 --no-header --out keys.csv
cut -d, -f3 keys.csv | sed 's/^key://' > ids.txt        # one numeric id per line (check one line first)
head -2 ids.txt
sort -u ids.txt | wc -l                                  # exact distinct count (truth); full path needs ~2 GB temp disk
sdm gen keys --count 5m --seed 6 --keyspace 5m --dist zipf:1.2 --no-header --out zipf.csv    # skewed stream for count-min
cut -d, -f3 zipf.csv | sort | uniq -c | sort -rn | head -20 > zipf_top20.txt                # exact heavy hitters
```

You implement the sketches in any language (specifications below), or read lesson 12.1-12.3 afterward and compare. For the
HyperLogLog part you may also use Redis: `docker compose -f ../../infra/compose/redis.yml up -d --wait` and `PFADD`/`PFCOUNT`
via `redis-cli --pipe`.

Specification:

* **Bloom(n, p):** `m = ceil(-n ln p / (ln 2)^2)` bits, `k = round((m/n) ln 2)` probes from two 64-bit hashes (`h1 + i*h2`).
* **HLL(p=14):** 16,384 registers, register = max rank, harmonic-mean estimator with linear-counting correction.
* **CountMin(eps, delta):** `w = ceil(e/eps)`, `d = ceil(ln(1/delta))` counters of 32 bits.

### Tasks

1. **Bloom.** Insert the first half of the distinct ids (use `sort -u | head`), then query (a) every inserted id (false negatives
   must be 0) and (b) every id from the other half (false-positive rate). Repeat for `p` = 10%, 1%, 0.1%. Compare measured FPR
   to `p`, and measure bits per key, resident memory and queries per second.
2. **Overfill.** Size the filter for `n` but insert `2n`, `4n` keys; chart FPR against fill ratio. Count the fraction of set
   bits (expect about 50% at design `n`).
3. **HLL accuracy over trials.** Run 50 trials with different hash seeds on the same stream; report mean and standard deviation
   of relative error; compare with `1.04/sqrt(16384) = 0.81%`. Then merge: sketch two halves separately, merge, and compare with
   the single-pass estimate (they must be identical registers).
4. **Count-min on a skewed stream.** Feed `zipf.csv`; compare estimates for the exact top-20 against `zipf_top20.txt`; report
   maximum overcount versus the bound `eps * N`. Then feed a **uniform** stream of the same size and show the relative error on
   small counts is far worse.
5. **Top-K.** Add a 100-entry candidate heap to the count-min sketch and report how many of the true top 20 it recovers.

### What to measure

FPR per design `p`, bits per key, probes per second, resident memory versus a hash set of the same keys; HLL error distribution;
count-min overcount versus bound.

### Expected observations

* Bloom bits/key: 4.8 at 10%, 9.6 at 1%, 14.4 at 0.1%; measured FPR within about 10% (relative) of the target when inserts equal
  `n`. Zero false negatives.
* Overfilled at 2n, a 1% filter's FPR is about 16%; at 4n about 68% (from `(1 - e^{-kn/m})^k` with `k = 7`, `m/n = 9.585`). About 50% of bits set at design load.
* Throughput: 5-30 M queries/s per core for an in-cache filter; far lower (2-6x) when the filter is hundreds of MB because every
  probe is a cache miss (a blocked variant restores most of it).
* A hash set holding 50M 8-byte keys needs 1-4 GB; the 1% Bloom filter for 50M keys is 60 MB (959.6M bits per 100M keys).
* HLL: sample standard deviation near 0.8%, about 95% of trials within 1.6%, memory 12-16 KB regardless of N; the merge of two
  half-sketches equals the full sketch's registers.
* Count-min: the top-20 estimates are within a few counts of truth (far below `eps * N`); on a flat stream, the error relative
  to small counts can exceed 100%.

### Break it

Merge two Bloom filters built with different `m`, or two HLLs with different `p`: show the merge is invalid (HLL: reject by
assertion; Bloom: silently wrong answers, FPR and false negatives appear). Then delete an element from a plain Bloom by
clearing its bits and show it introduces false negatives for other keys.

### Reflection

1. Where would you place a Bloom filter in front of an LSM or a crawler, and what must happen on a "yes"? 2. Why can HLL not
answer "users who saw both A and B", and what workaround exists (inclusion-exclusion on unions; its error blow-up)? 3. Would you
use HLL for per-customer billing? 4. What would you do when the Bloom filter exceeds its design `n`?

### Cleanup

`rm -f keys.csv ids.txt zipf.csv zipf_top20.txt; docker compose -f ../../infra/compose/redis.yml down -v`

---

## Lab 6: Geohash proximity search: precision, candidates and border recall

### Goal

Build a nearby-points search with geohash prefixes, and measure candidates fetched per result at each precision and the recall
loss of the single-cell shortcut near cell borders.

### Setup

`sdm` has no geo generator, so make points with `awk` (uniform over a 40 km x 40 km box around San Francisco, 1M points,
seeded). Implement `encode(lat, lon, precision)` and `neighbors(cell)` in any language (spec in lesson 11.3; the test vector
`(57.64911, 10.40744) -> u4pruydqqvj` must pass).

```sh
awk 'BEGIN{srand(11); for(i=1;i<=1000000;i++) printf "%d,%.6f,%.6f\n", i, 37.60+rand()*0.36, -122.60+rand()*0.46}' > pts.csv
awk 'BEGIN{srand(12); for(i=1;i<=1000;i++) printf "%.6f,%.6f\n", 37.65+rand()*0.26, -122.55+rand()*0.36}' > queries.csv
```

Store an index in any structure: a sorted file of `geohash8,id,lat,lon` with binary search over prefix, a SQLite or Postgres
table with a `text_pattern_ops` B-tree on `geohash`, or a hash map from cell to list. For Postgres: `docker compose -f
../../infra/compose/postgres.yml up -d --wait`, load with `\copy`, `CREATE INDEX ON pts (geohash text_pattern_ops)`.

### Tasks

1. **Ground truth.** For each of 1,000 query points and radius `r` in {200 m, 1 km, 5 km}, compute true neighbors by brute-force
   haversine over all 1M points (a slow but exact baseline; sample 100 queries if too slow).
2. **Precision table.** For each precision 4-8, report cell width and height in meters at this latitude (decode a bbox and
   convert; at 37.7 N, one degree of longitude is about 88 km, one degree of latitude about 111 km).
3. **Single-cell search.** Query the cell containing the point at the precision whose cell is at least `r` wide; filter by
   haversine. Report recall (fraction of true neighbors found) and candidates per true result.
4. **Nine-cell search.** Same, with the cell plus its 8 neighbors. Report recall (must be 100%) and candidates per result.
5. **Wrong precision.** Use a cell far smaller than `r` (nine cells of 150 m for r = 1 km) and show recall drops although you
   queried nine cells.
6. **Border points.** Take the 50 queries closest to a cell edge at precision 6 and compare single-cell recall on those versus
   the full set.
7. **Planetary edges.** Run `neighbors` for a cell on the 180 degree meridian and one at 89 degrees latitude; check it wraps
   longitude and omits non-existent rows.

### What to measure

Recall and candidates-per-result by `(r, precision, 1 cell or 9 cells)`; query latency per approach; index size.

### Expected observations

* Single-cell recall is far below 100%, and depends only on geometry: for a query point uniform inside a square cell of side
  `s`, the fraction of the radius-`r` disc inside that cell averages about 31% for `s = r`, 62% for `s = 2r` and 74% for
  `s = 3r` (Monte Carlo). Near borders it falls below 10%.
* Nine-cell recall is 100% when the cell is at least `r` on both sides (cell height at precision 6 is about 610 m, so for r = 1
  km use precision 5, 4.9 km cells, or precision 6 with a wider neighbor ring).
* Candidates per result at the right precision is roughly 5-30 for nine cells, because the nine-cell area is 9 times a cell
  that is about `r` across, versus the circle's `pi r^2`; the ratio of areas, `9 * (2r)^2 / (pi r^2)` is about 11.5 for cells
  of width `2r`, and about 2.9 for cells of width `r`.
* Larger precision (smaller cells) cuts candidates but needs more cells per query to keep recall; the covering approach (S2
  region coverer) formalizes that.

### Break it

Query a point at (0.0, 0.0) and at (0.0, 179.99999), and a point 20 m away from a precision-4 boundary: demonstrate cells that
are adjacent in space but share no geohash prefix, and that a naive prefix-only index returns nothing across the boundary.

### Reflection

1. What changes if the density is 1,000x higher in downtown than at the edges (quadtree or adaptive precision)? 2. Why is H3's
"equidistant neighbors" property useful for smoothing but irrelevant for exact radius search? 3. How do you handle moving points
(drivers), and what is the write rate versus read rate?

### Cleanup

`rm -f pts.csv queries.csv; docker compose -f ../../infra/compose/postgres.yml down -v`

---

## Lab 7: Idempotent, backfillable daily batch

### Goal

Show that a naive append-based daily job double counts on retry, replace it with a partition-overwrite job published atomically,
and run a parallel backfill.

### Setup

Seven days of events (200/s for 7 days is 120M rows; use 100/s and a 3-day span for the quick path):

```sh
sdm gen events --count 4m --seed 21 --rate-per-sec 10 --start 2026-02-01T00:00:00Z --no-header --out week.csv   # about 4.6 days at 10/s
mkdir -p land out_naive out_good
# Land by event date: one file per day.
awk -F, '{d=substr($1,1,10); print > ("land/dt=" d ".csv")}' week.csv; ls land | head
```

### Tasks

1. **Naive job.** `naive.sh DATE`: `awk` counts events per `(country, event_type)` for that date and **appends** rows
   `DATE,country,type,count` to `out_naive/daily.csv`. Run for all days, then run day 2 again (simulating a retry). Compute the
   total and show it differs from the number of input events.
2. **Good job.** `good.sh DATE`: compute into a temporary directory `out_good/.tmp.DATE.$$/part.csv`, then publish with `mv` of
   the directory to `out_good/dt=DATE` (on a local file system, rename of a directory is atomic; first `rm -rf` the old one, or
   rename to a versioned name and flip a `current` symlink). Parameterize by `DATE` only; never call `date`.
3. **Retry safety.** Run `good.sh` twice for the same date; show `sdm util checksum` of the output (use it on the CSV file) is
   identical. Run it for all days in any order; the final result is order-independent.
4. **Backfill.** Rerun all days with `xargs -P 4`, then validate: total of counts equals the number of input events (use
   `wc -l`), checksum per partition is stable.
5. **Late data.** Append 1,000 late events with timestamp on day 1 to `land/dt=...` after day 1 was already processed. Rerun day 1
   only; show only `out_good/dt=day1` changed (compare per-partition checksums).
6. **Reconciliation hook.** Write the "volume and freshness" check from lesson 10.5: fail if any day's count differs from the
   expected input line count, or any day has zero rows.

### What to measure

Total rows versus truth for naive and good runs; checksums per partition; backfill wall-clock at `-P 1`, `-P 4`.

### Expected observations

* The naive total exceeds the truth by exactly the number of rows of the retried day.
* The good job's per-partition checksum is bit-identical across reruns; backfill at `-P 4` is up to about 3x faster than `-P 1`
  on a 4-core machine (disk permitting); late-data rerun touches exactly one partition.

### Break it

Kill `good.sh` (`kill -9`) between writing the temp directory and the `mv`. Show readers see either the old full day or nothing,
never half a day; and that a rerun cleans up the stale `.tmp.*`. Then make a variant that writes directly into
`out_good/dt=DATE/` and kill it mid-write: show the half-written partition is visible. Finally add `date +%F` to the job and
rerun a historical day: describe what it breaks.

### Reflection

1. What is the equivalent of the atomic `mv` on object storage? 2. How does a table format like Iceberg or Delta provide it?
3. Which of the five rules in lesson 9.2 did the naive job violate? 4. How would you handle a schema change that adds a column
to history?

### Cleanup

`rm -rf land out_naive out_good week.csv`

---

## Lab 8: CDC and the stalled replication slot

### Goal

Reproduce the lesson's "stalled consumer pins WAL" hazard on Postgres logical replication, observe retained WAL growing, and
cap it.

### Setup

The `postgres.yml` stack does not enable logical decoding. Use its equivalent plus `wal_level=logical`:

```sh
docker run -d --name cdc-pg -e POSTGRES_USER=app -e POSTGRES_PASSWORD=app -e POSTGRES_DB=app -p 5433:5432 postgres:16 \
   -c wal_level=logical -c max_replication_slots=4 -c max_wal_senders=4 -c max_wal_size=256MB
pgc() { docker exec -i cdc-pg psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
pgc -c "CREATE TABLE kv (k int PRIMARY KEY, v text); SELECT pg_create_logical_replication_slot('lab8', 'test_decoding');"
```

(`test_decoding` ships with Postgres; it stands in for the `pgoutput` slot Debezium would hold.)

### Tasks

1. Insert 10 rows. Read the changes without consuming: `SELECT * FROM pg_logical_slot_peek_changes('lab8', NULL, NULL);`.
   Identify BEGIN, INSERT with column values, COMMIT. Do an UPDATE and a DELETE and read them: note the delete carries only the key.
2. Monitor retained WAL for the slot:
   `SELECT slot_name, active, pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn)) AS retained FROM pg_replication_slots;`
3. Generate load (about 1M updates, `pgc -c "INSERT INTO kv SELECT g, repeat('x',100) FROM generate_series(1,1000000) g
   ON CONFLICT (k) DO UPDATE SET v = excluded.v"` repeated 5 times) without consuming. Watch `retained` and the size of
   `/var/lib/postgresql/data/pg_wal` (`docker exec cdc-pg du -sh .../pg_wal`).
4. Consume with `pg_logical_slot_get_changes('lab8', NULL, 100000)` in a loop and watch retained WAL drop after the next
   checkpoint (`CHECKPOINT;`).
5. Cap it: `ALTER SYSTEM SET max_slot_wal_keep_size = '512MB'; SELECT pg_reload_conf();`. Repeat the load and observe the
   slot's `wal_status` change from `reserved` to `unreserved` to `lost`.
6. Explain what a consumer must do when its slot is `lost` (re-snapshot, then restart streaming).

### What to measure

Retained WAL bytes over time under write load; `wal_status`; disk used by `pg_wal`.

### Expected observations

* With no cap, `pg_wal` grows with every write, well past `max_wal_size` (that setting is a checkpoint target, not a limit
  while a slot pins WAL). Retention is roughly the WAL volume you wrote: hundreds of MB for the loads above.
* After consumption plus a checkpoint, retained size falls toward a few MB.
* With the cap, the slot is invalidated (`lost`) once the limit is exceeded and the primary stays healthy: you traded
  consumer correctness for primary availability, which is the right trade.

### Break it

Fill a small disk deliberately: run the container with `--tmpfs /var/lib/postgresql/data:size=512m` instead, leave the slot
unconsumed, and write until the primary PANICs with "No space left on device". Record the timeline and how long recovery takes.

### Reflection

1. Which alert would have caught this, and at what threshold? 2. Why do Debezium connectors send heartbeats? 3. How do you
stitch an initial snapshot to the stream without gaps? 4. Compare the outbox pattern's guarantees to CDC on business tables.

### Cleanup

`docker rm -f cdc-pg`

---

## Lab 9: Capacity, durability and cost estimator (estimation variations)

### Goal

Build a 40-line calculator and use it to answer the estimation questions an interviewer asks of every storage design, then find
which assumption moves the answer most.

### Setup

Any language or `awk`/`bc`. Inputs: events/day, bytes/event, compression ratio, retention, replication or erasure scheme,
request fees, egress fraction.

### Tasks

1. **Clickstream storage.** 100M events/day at 100 B: raw per year, compressed at 8x, replicated 3x versus RS(10,4); monthly
   object-storage cost at $0.023/GB-month (state this is an assumed price).
2. **Durability.** Reproduce lesson 3.3: per-group annual loss probability for 3x replication and RS(10,4) with `lambda = 2%`
   and repair windows of 1 day, 3 days and 7 days. Plot the sensitivity (it is the fourth power versus the square of `w`).
3. **Search index.** 5M products at 2 KB per doc, index overhead 2.5x, 1 replica; heap and RAM per node if the index must fit in
   page cache; shard count at a 30 GB target; QPS capacity if one node does 400 qps at your measured p99 (from Lab 3).
4. **Time series.** 10,000 hosts x 100 metrics at 10 s: samples per second, bytes per day at 16 B raw and at 1.4 B (Gorilla),
   active-series memory at 2 KB per series; then add a `user_id` label and recompute.
5. **Sketch memory.** Distinct viewers for 1B videos with HLL at 12 KB each versus exact sets of 100 average viewers each.
6. **Request fees.** 1 billion 4 KB objects versus 4 TB in 128 MB files: PUT fees at $0.005 per 1,000 and monthly GET fees at
   $0.0004 per 1,000 for 10 reads each.
7. **Sensitivity.** For each answer, state the assumption which, if 3x wrong, changes the architecture.

### What to measure

Each result with units; a sensitivity table.

### Expected observations

(Verify yours against these; recompute twice.) Task 1: raw 3.65 TB/year (10 GB/day), compressed at 8x 456 GB, 3x replicated 1.37 TB, RS(10,4)
638 GB; at $0.023/GB-month about $31.5/month versus $14.7/month (uncompressed and 3x replicated: 10.95 TB, about $252/month).
Task 2: replication loses `3 * lambda * (lambda * w / 365)^2` per group-year: 1.8e-10 at 1 day and 8.8e-9 at 7 days (49x worse),
while RS(10,4) scales with `w^4`: 2,401x worse at 7 days. Task 3: 5M x 2 KB = 10 GB of documents, 25 GB of index per copy,
50 GB with one replica; at a 30 GB shard target a single primary shard suffices, and each node wants 25 GB of page cache plus
heap, so size nodes at about 32-64 GB RAM. Task 4: 10,000 x 100 / 10 s = 100,000 samples/s, 8.64 billion/day, 138 GB/day at 16 B versus
12 GB/day at 1.4 B; 1,000,000 series at 2 KB is 2 GB of head memory (a 10M-value `user_id` label would multiply series by
10^7 and is not survivable). Task 5: 1B x 12 KB = 12 TB of dense HLL versus about 800 GB of exact 8-byte ids at 100 viewers
each: dense HLL loses for small sets, which is why HLL++ has a sparse representation. Task 6: 1B objects at $0.005/1,000 is
$5,000 to write and 10B GETs a month cost $4,000; 4 TiB in 128 MiB files is 32,768 objects, about $0.16 to write.

### Break it

Change one assumption at a time to 3x (compression 8x to 2.7x, retention 1 year to 3 years, replica count 1 to 3). Rank the
parameters by cost impact and by whether they change the architecture class (one node versus a cluster).

### Reflection

1. Which line item will dominate at 10x scale? 2. Where is your estimate least certain and how would you measure it? 3. Why is
the `sdm`-measured number better than the vendor's marketing number?

### Cleanup

Nothing to clean up.

---

## Lab 10: Rebuild the serving store from the system of record

### Goal

Prove the lesson's rule "every serving store is rebuildable" by deleting the Elasticsearch index and rebuilding it from
Postgres, timing it and checking it matches.

### Setup

Postgres and Elasticsearch both running; Lab 3's mapping helper `mk` and loader are available.

```sh
docker compose -f ../../infra/compose/postgres.yml up -d --wait
docker compose -f ../../infra/compose/elasticsearch.yml up -d --wait
sdm gen products --count 200k --seed 31 --out products.csv
pg -c "CREATE TABLE products (id bigint PRIMARY KEY, sku text, title text, category text, price_cents bigint, currency text, stock int, created_at timestamptz, version bigint DEFAULT 1)" 
pg -c "\copy products(id,sku,title,category,price_cents,currency,stock,created_at) FROM STDIN WITH (FORMAT csv, HEADER true)" < products.csv
```

### Tasks

1. Write `reindex.sh` that exports `SELECT row_to_json(p) FROM products p` in batches by primary key range, converts to bulk
   format with `_id = id` and `version_type=external` using the `version` column, and loads to a new index `products_v2`.
2. Time the full rebuild; then swap an alias `products` from `products_v1` to `products_v2` atomically (`POST _aliases` with two
   actions) while a loop runs searches against the alias; confirm zero failed requests.
3. **Diff.** Compare counts and per-id checksums between Postgres and ES (sort ids, hash id and title; `sdm util checksum` on
   both exports). Write a function that reports missing, extra and stale ids.
4. **Drift.** Update 1,000 rows in Postgres without telling ES (simulating a lost event), run the diff, then repair only the
   differing ids and show idempotent reindexing (re-send the same version; ES rejects as a version conflict, not an error).
5. Extrapolate: your rebuild rate in docs/s times 5M documents is the recovery time objective for the catalog index. Is that
   acceptable? What would you change (parallel readers, more shards temporarily, refresh off)?

### What to measure

Rebuild docs/s, alias swap gap, diff runtime, repair size.

### Expected observations

200k documents rebuild in 20-90 s with refresh off (hardware-dependent), 5-20k docs/s per bulk stream; the alias swap shows no
failed searches; the diff finds exactly 1,000 stale documents; repeated version-conflict replies are the expected sign of
idempotence.

### Break it

Delete the index with the alias still pointing at it (`DELETE products_v1`) and watch the search path return 404. Then restore
the alias to the rebuilt index. Time your outage; this is what "never tested the rebuild" costs.

### Reflection

1. Why external versioning rather than "last write wins"? 2. How would CDC change who produces the events? 3. How often
should the diff run, and what is the cost of running it hourly?

### Cleanup

`docker compose -f ../../infra/compose/elasticsearch.yml down -v; docker compose -f ../../infra/compose/postgres.yml down -v`

---

## Tool requests

* `sdm gen events --disorder "exp:2s,tail:0.01:120s"`: emit events in arrival order with configurable lateness, so Lab 4 needs
  no awk preamble. Also `--emit-arrival-ts` to add an arrival time column.
* `sdm gen geo --count N --bbox lat0,lon0,lat1,lon1 [--hotspots K]`: points for Lab 6 with optional density skew.
* `sdm gen products --format bulk-ndjson` (Elasticsearch `_bulk` action lines included, `--id-as-doc-id`).
* `sdm load http --body-file-list FILE` (one body per request, round-robin) so POST search bodies can vary per request in Lab 3.
* `sdm util checksum --by-column N` (per-key checksums, to localize diffs in Labs 7 and 10).
* `sdm sim` mode for erasure-coding durability (`--scheme rs:10:4 --afr 0.02 --repair 1d`) to check Lab 9's closed form.
