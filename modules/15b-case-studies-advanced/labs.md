# Module 15b labs: advanced case studies, scaled-down builds

Ten labs, one per design in the lesson (payments, ride hailing, video, job scheduler, autocomplete and crawler, collaborative
editing, metrics system, distributed cache and CDN, flash-sale ticketing, multi-region). Numbering matches the lesson's "Lab spec"
subsections (15b.1 to 15b.10). Each lab folds in an **estimation variation** (recompute the lesson's number with a changed
assumption, then measure) and a **failure variation** (the Break it step).

You build the service in any language and store. Labs specify observable behavior, datasets with fixed seeds, load, break-it, and
expected ranges. Write your prediction before every load run, then compare. Numbers marked "hardware-dependent" move with your
CPU, disk and Docker VM; judge shapes and ratios and record exact values (date, git SHA, commands, seeds, raw numbers).

Time: 1.5-3 hours per lab (the fuzzing, ledger and flash-sale labs are the longest). **Quick path** is minutes on a laptop; the
**full path** uses the lesson's scale where it fits in about 6 GB Docker RAM.

---

## 0. Common setup (do once)

```sh
# From the repo root.
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
sdm backend --help | head -3 && sdm proxy --help | head -3
mkdir -p work/m15b && cd work/m15b
pg()  { docker compose -f ../../infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
```

Conventions. `sdm backend` exposes `POST /__admin/config` and `GET /__admin/stats`; `sdm proxy --listen :P --upstream HOST:PORT
--admin :AP` accepts `POST /faults` (`latency_ms`, `jitter_ms`, `drop_rate`, `blackhole`, `refuse`, `bandwidth_kbps`, `corrupt_rate`,
`after_bytes_close`, `partition`), `GET /faults` and `DELETE /faults`. `sdm load http` is open loop: set `--concurrency` to at least
`rps x p99_seconds x 4`. Invariant checks are SQL queries that must return zero rows; run them from a script every few seconds
during the run, not once at the end.

---

## Lab 1 (15b.1): Payments: idempotency, ledger invariants, UNKNOWN outcomes

### Goal

Build a three-step payment flow (record intent with a persisted PSP idempotency key, call the PSP, record the outcome with a
balanced ledger transaction) and prove with invariant queries that no failure produces a double charge, an unbalanced
transaction or a payment stuck in limbo.

### Setup

```sh
docker compose -f ../../infra/compose/postgres.yml up -d --wait
pg <<'SQL'
CREATE TABLE payments (id uuid PRIMARY KEY, merchant_id bigint, amount_minor bigint CHECK (amount_minor > 0), currency char(3),
   state text NOT NULL, psp_ref text UNIQUE NOT NULL, captured_minor bigint DEFAULT 0, refunded_minor bigint DEFAULT 0,
   CHECK (refunded_minor <= captured_minor));
CREATE TABLE idempotency (merchant_id bigint, key text, request_hash text, response jsonb, state text, PRIMARY KEY (merchant_id, key));
CREATE TABLE ledger_line (txn_id uuid, line_no int, account_id bigint, amount_minor bigint, currency char(3), PRIMARY KEY (txn_id, line_no));
SQL
sdm backend --port 8300 --name psp &                       # toy PSP
curl -s -XPOST localhost:8300/__admin/config -d '{"latency_ms":{"dist":"lognormal","mean":80,"p99_factor":6},"error_rate":0.05}'
sdm proxy --listen :8301 --upstream localhost:8300 --admin :8391 &   # your service calls the PSP through :8301
sdm gen trace --kind payments --rate-per-sec 1000 --duration 120s --seed 1501 --out pay.trace
seq 1 200000 | sed 's#^#/v1/pay?ref=#' > paths.txt
awk 'BEGIN{srand(1502)} rand()<0.2' paths.txt >> paths.txt     # 20% duplicates; your service uses ref as the idempotency key
```

Your service: `POST /v1/pay?ref=R` (a simplified `POST /v1/payments`). Steps: (1) in one transaction insert `payments(state='AUTH_PENDING')`
and the idempotency row; (2) call the PSP with a deterministic `psp_ref` derived from the payment id (never regenerate on retry);
(3) in one transaction set the final state and insert at least two ledger lines (customer funds, merchant payable) per captured payment.
A PSP timeout leaves `AUTH_PENDING`/`UNKNOWN` and a reconciler or retry resolves it by querying the PSP with the same `psp_ref`.

### Tasks

1. **Baseline (naive retries).** Run with no idempotency key (retries create new payments): drive with `sdm load http --url http://localhost:8080
   --method POST --path-file paths.txt --rps 1000 --duration 3m --warmup 10s --report json --out naive.json`. Compare the PSP's `served` count
   (`GET :8300/__admin/stats`) with distinct refs.
2. **Keyed run.** Enable idempotency keyed on `ref`; same run. Count payments created, replays, PSP served versus distinct refs.
3. **Invariants.** Run every 5 s: `SELECT txn_id, currency FROM ledger_line GROUP BY 1,2 HAVING sum(amount_minor) <> 0;`,
   `SELECT txn_id FROM ledger_line GROUP BY 1 HAVING count(*) < 2;`, and `SELECT id FROM payments WHERE state='AUTH_PENDING' AND now() - created > interval '60 s'`
   (add a `created` column).
4. **Hot account.** Add `UPDATE accounts SET balance = balance + :fee WHERE id = :platform_fee` into each payment transaction and measure throughput;
   then replace it with 16 sub-accounts (`id = fee_account % 16`) summed at read time. Report tx/s for each.
5. **Refund race.** 200 concurrent refunds of 1 minor unit on a payment captured for 100 minor units; count successes and check `refunded_minor <= captured_minor`.
6. **Export checksum.** `COPY ledger_line TO STDOUT WITH CSV | sdm util checksum -` before and after each failure.

### What to measure

Payments, replays, PSP served versus distinct refs; p50/p99 excluding PSP time; invariant query results over time; stuck payments; tx/s with and without the hot account;
refund successes.

### Expected observations

* Naive retries make PSP served exceed distinct refs by roughly the retried fraction; keyed runs show equality (or at most the PSP-level retries you chose).
* Unbalanced transactions: 0; duplicate charges: 0; p99 excluding PSP time under 100 ms at 1k/s on a laptop (hardware-dependent).
* A single hot fee account serializes on one row: throughput falls to roughly `1 / lock_hold_time` (a few hundred to a couple thousand tx/s); 16 sub-accounts recover most of it.
* Refunds: at most 100 successes of 1 unit; invariant holds; losers receive a 422.

### Break it

(1) `kill -9` the service between the PSP response and the outcome commit, three times under load; after recovery no payment stays in `AUTH_PENDING` over 60 s and the ledger checksum equals
the checksum recomputed from payment states. (2) `curl -XPOST localhost:8391/faults -d '{"drop_rate":0.2}'` then `{"blackhole":true}` for 30 s: timeouts must produce `UNKNOWN`, not `FAILED`, and resolve through the query path.
(3) Insert a deliberately unbalanced transaction and confirm the checker, not a human, finds it within its interval.

### Reflection

1. Why is a timeout not a failure? 2. What would a cross-PSP failover do to your idempotency guarantees? 3. What would the reconciler three-way join compare (ledger, PSP settlement, bank)?

### Cleanup

`kill %1 %2; docker compose -f ../../infra/compose/postgres.yml down -v; rm -f pay.trace paths.txt`

---

## Lab 2 (15b.2): Ride hailing: geo index, update rate and double-dispatch

### Goal

Show that the driver geo index is tiny and the update rate is the problem; find the cell size that minimizes nearby-query latency; verify recall against brute force; prove a
CAS on driver state prevents double offers.

### Setup

```sh
# Driver updates: 200k drivers, uniform updates. Map key -> home point plus drift (seed 1503).
sdm gen keys --keyspace 200000 --dist uniform --read-ratio 0 --count 5m --seed 1503 --no-header --out upd.csv
awk -F, '{k=substr($3,5)+0; lat=37.40+((k*2654435761)%100000)/100000*0.30+(($1%1000)-500)/1e6;
          lon=126.80+((k*40503)%100000)/100000*0.40; printf "/v1/drivers/%d/location?lat=%.6f&lon=%.6f\n",k,lat,lon}' upd.csv > upd_paths.txt
# Queries: 1,000 hot pickup points with Zipf skew (seed 1504); rank selects the point.
sdm gen keys --keyspace 1000 --dist zipf:1.1 --read-ratio 1 --count 1m --seed 1504 --no-header --out q.csv
awk -F, '{r=substr($3,5)+0; lat=37.40+((r*2654435761)%100000)/100000*0.30; lon=126.80+((r*40503)%100000)/100000*0.40;
          printf "/v1/nearby?lat=%.6f&lon=%.6f&k=5\n",lat,lon}' q.csv > q_paths.txt
```

(If the key column in your `gen keys` output has a different prefix, adjust the `substr`; check `head -2 upd.csv`.) Service: in-memory grid
index (geohash cell to set of drivers), `PUT /v1/drivers/{id}/location`, `GET /v1/nearby` with ring expansion, `?exact=1` brute force.

### Tasks

1. **Update load.** `sdm load http --url http://localhost:8400 --method PUT --path-file upd_paths.txt --rps 100000 --duration 2m --concurrency 2000 --report json --out upd.json`
   (use `--rps 20000` on a quick path). Measure sustained updates/s and CPU.
2. **Query under updates.** Concurrently run `--path-file q_paths.txt --rps 2000`; record nearby p50/p99.
3. **Recall.** For 10,000 queries compare `k=5` to `?exact=1`; report recall@5.
4. **Cell-size sweep.** Run precision 5, 6, 7; for each record p99 and candidates scanned per query (a counter in your service). Plot.
5. **Memory.** Resident bytes per driver at 200k and 1M drivers.
6. **Estimation variation.** The lesson sizes 1M drivers at one update per 4 s = 250k updates/s. Recompute at one update per second with 5M drivers, state the CPU you need at your measured updates/s per core,
   and decide whether you still shard by city for capacity or only for blast radius.
7. **Double dispatch.** 1,000 concurrent trip requests against 50 free drivers; with `UPDATE drivers SET state='OFFERED', offer_id=:o WHERE id=:d AND state='FREE'` count drivers with two offers; then remove
   the predicate and count again.

### What to measure

Updates/s; nearby p99 with and without updates; recall; candidates per query by precision; bytes per driver; double offers.

### Expected observations

* The index for 1M drivers is about 100 MB; the bottleneck is the update stream (CPU and syscalls), not memory.
* Latency vs cell size is U-shaped: too coarse scans hundreds of points; too fine probes many empty cells; the minimum is near cells holding single-digit to a few dozen drivers (approximate).
* Recall exactly 1.0 with correct ring expansion and a stopping bound that checks the k-th distance against the ring radius; below 1.0 if only the home cell is scanned.
* With the CAS: exactly 50 assignments and no driver with two offers; without it, some drivers receive several.

### Break it

Kill the index process and time recovery (about two update intervals, since drivers re-announce). Remove the CAS and rerun the 1,000 vs 50 test. Put `sdm proxy` with `drop_rate` 0.1 between drivers and service and
show staleness grows but nothing breaks.

### Reflection

1. What invalidates a driver's cell membership when updates are lost? 2. How does surge pricing form a feedback loop and how is it smoothed? 3. Why must the quote be locked for the trip?

### Cleanup

`rm -f upd.csv q.csv upd_paths.txt q_paths.txt`

---

## Lab 3 (15b.3): Video: resumable upload, parallel pipeline, segment cache

### Goal

Exercise three mechanisms: multipart upload that survives cut connections, chunk-parallel processing whose speedup obeys Amdahl's law, and a two-tier cache with request collapsing.

### Setup

```sh
docker compose -f ../../infra/compose/minio.yml up -d --wait && docker compose -f ../../infra/compose/kafka.yml up -d --wait
head -c 200m /dev/urandom > video.bin && shasum -a 256 video.bin > video.sha
sdm proxy --listen :9100 --upstream localhost:9000 --admin :9190 &       # between client and MinIO
sdm gen keys --keyspace 200000 --dist zipf:0.9 --read-ratio 1 --count 10m --seed 1505 --no-header --out segs.csv
```

### Tasks

1. **Part A: upload.** Upload `video.bin` in 8 MiB parts through `:9100` (credentials `minioadmin`/`minioadmin`; Lab 1 of Module 14 shows the CLI). During transfer run `curl -XPOST localhost:9190/faults -d '{"after_bytes_close":3000000}'`
   so connections die mid-part. Your client lists parts, re-uploads only the missing ones, completes, and the downloaded SHA-256 matches `video.sha`.
2. **Part B: pipeline.** Simulate transcoding: 32 chunk tasks, each burns 200 ms of CPU, plus a serial split step of 300 ms and a serial merge/manifest step of 200 ms. Run with W = 1, 4, 8, 16, 32 workers. Compute the predicted
   speedup `S(W) = (T_serial + T_par) / (T_serial + T_par / min(W, C))` with `C` your core count, and compare.
3. **Part C: delivery.** `sdm sim cache --policy lru --capacity 1000 --trace segs.csv --sweep "1000,5000,20000,100000"`. Then chain two tiers: write the first tier's miss stream to a file (your own small simulator or the
   `sdm sim cache` output if it can emit misses) and use it as the second tier's trace; verify total miss ratio = product of tier miss ratios (when the tiers are independent LRUs).
4. **Request collapsing.** In front of an origin (`sdm backend` with `latency_ms` const 200), implement an edge with and without single-flight. Fire 1,000 simultaneous requests for one cold segment; read the origin's `served`.
5. **Estimation variation.** The lesson computes ingress 0.87 GB/s average and about 11k cores average for the ladder. Recompute at 1M uploads/day with 10-minute 300 MB sources; what is the cores-per-peak if the queue absorbs peaks for 2 hours?

### What to measure

Resumed parts; checksum equality; wall time per W and the fitted serial fraction; hit ratio per capacity and per tier; origin fetches for the collapsed request.

### Expected observations

* Upload completes with the same checksum after N forced disconnects; bytes re-sent are at most one part per cut.
* Speedup follows the formula until W exceeds the cores or the serial parts dominate: with 0.5 s serial and 6.4 s parallel, the serial fraction is about 7% and the asymptote is about 13.8x; measured speedup flattens near 8-14x.
* Hit ratio rises concavely with capacity: the first 1% of the catalog earns the most. The two-tier miss rate is the product (for example 0.30 x 0.50 = 0.15).
* Without single-flight the origin serves hundreds of fetches (the request rate times 200 ms); with it, exactly 1.

### Break it

Kill a worker holding a chunk: the job completes and `sdm util checksum` of the output listing equals the checksum of an uninterrupted run. Enqueue a poison chunk that always crashes: dead-letter after 3 attempts, the video
marked `failed`, other videos unaffected.

### Reflection

1. Why can the upload API tier never see the bytes? 2. Why are segments immutable but manifests mutable? 3. How would per-title bitrate ladders change the compute estimate?

### Cleanup

`kill %1; docker compose -f ../../infra/compose/minio.yml down -v; docker compose -f ../../infra/compose/kafka.yml down -v; rm -f video.bin segs.csv`

---

## Lab 4 (15b.4): Job scheduler: due-time bursts, leases and fencing

### Goal

Measure dispatch lateness through a cron-clustering burst, prove at-least-once with no lost jobs after crashes, and show that fencing tokens protect against a paused worker.

### Setup

```sh
docker compose -f ../../infra/compose/postgres.yml up -d --wait
sdm gen events --count 5m --rate-per-sec 20000 --burst "at=30s,len=10s,x=10" --seed 1507 --format csv --no-header --out due.csv
pg -c "CREATE TABLE jobs (job_id bigint PRIMARY KEY, scheduled_for timestamptz NOT NULL, state text DEFAULT 'due', lease_until timestamptz, token bigint DEFAULT 0, dispatched_at timestamptz, finished_at timestamptz)"
pg -c "CREATE INDEX ON jobs (scheduled_for) WHERE state='due'"
# Load: scheduled_for = now() + 30 s + (event offset); job_id = user_id column. Do this with a staging table and an INSERT ... SELECT.
```

Dispatcher claim query (disjoint across dispatchers):
`UPDATE jobs SET state='running', lease_until=now()+interval '30 s', token=token+1 WHERE job_id IN (SELECT job_id FROM jobs WHERE state='due' AND scheduled_for <= now() ORDER BY scheduled_for LIMIT 500 FOR UPDATE SKIP LOCKED) RETURNING job_id, token;`
Workers call `complete(job_id, token)` which updates `WHERE job_id=:j AND token=:t`.

### Tasks

1. Run 1, 2 and 4 dispatchers. Record claims/s per dispatcher, lateness `dispatched_at - scheduled_for` p50/p99 during the burst, dispatches per job (must be 1 with no failures).
2. Compute the backlog age during the burst directly: `now() - min(scheduled_for)` of due rows each second.
3. **Estimation variation.** The lesson designs for 20k fires/s. Recompute for 10% of 50M jobs firing in the 60 s after the hour; what claim rate and batch size does each dispatcher need, and how many dispatchers at your measured claims/s?
4. **Misfire policy.** Stop all dispatchers for 10 minutes for a recurring every-minute job; implement `fire_once`, `skip`, `fire_all` and verify each produces the expected number of runs.

### What to measure

Lateness percentiles over time; backlog age; claims/s; duplicates; lost jobs.

### Expected observations

* Lateness stays near the poll interval while capacity exceeds the burst; once offered rate exceeds capacity it grows linearly with the backlog. More dispatchers scale until Postgres write throughput limits.
* With `SKIP LOCKED`, dispatchers never block each other; without it they serialize on the same rows.

### Break it

(1) `kill -9` a dispatcher mid-burst: after the lease expires every job runs at least once; `sdm util checksum` of the distinct dispatched job ids equals the checksum of the input ids.
(2) `kill -STOP` a worker past its lease, then `kill -CONT`: its late `complete` returns 409 (stale token), and the effect table holds the second attempt's result only.
(3) Make one dispatcher use its own clock plus 30 s: it fires early; switch to DB time (`now()` in SQL) and the problem disappears.

### Reflection

1. Why is "exactly-once" impossible here and what do you promise instead? 2. How does cron clustering change capacity planning? 3. Which clock is authoritative?

### Cleanup

`docker compose -f ../../infra/compose/postgres.yml down -v; rm -f due.csv`

---

## Lab 5 (15b.5): Autocomplete and crawler

### Goal

Compare a top-k trie with a sorted array for prefix lookups on a Zipf query log, and run a polite crawler against 200 simulated hosts.

### Setup

```sh
sdm gen products --count 1m --seed 1508 --format csv --out p.csv                         # 1M titles = query universe
sdm gen keys --keyspace 1000000 --dist zipf:1.0 --read-ratio 1 --count 20m --seed 1509 --no-header --out q.csv   # popularity trace
for p in $(seq 8100 8299); do sdm backend --port $p --name h$p & done                   # 200 hosts
sdm gen graph --users 1000000 --avg-follows 20 --followee-skew zipf:1.1 --seed 1508 --out links.csv
```

### Tasks

1. **Index build.** Aggregate counts per title with `sort | uniq -c`. Build (a) a top-k trie (each node stores its best 10) and (b) a sorted array of titles with a range-max structure for top-k. Record build time and resident memory.
2. **Lookup latency.** Single-threaded in-process benchmark: every prefix of length 1-6 of each of 100k sampled queries. Report p50/p99. Verify top-10 against brute force on 10,000 random prefixes.
3. **CDN hit ratio.** Convert the prefix workload into a key trace and run `sdm sim cache --policy lru --capacity N --trace FILE --sweep "1000,10000,100000"`.
4. **Estimation variation.** The lesson: 2B prefix requests/day, 70k/s peak. Recompute for 5 requests per search with a 300 ms debounce versus 2; what is the effect on peak QPS and CDN offload?
5. **Crawler.** Host = `page_id mod 200`; the frontier keeps a per-host queue and `next_allowed_at`; fetch via `GET http://localhost:PORT/work?ms=0`. Log fetch times per host; compute the minimum gap per host with `sdm util histogram` on gap values.
6. **Dedup.** A Bloom filter for seen URLs sized for 1B URLs at 1%: compute bits and memory (9.6 bits per URL, about 1.2 GB), then size for your 1M-page test and measure the false-positive count.

### What to measure

Build time, memory, lookup p50/p99; hit ratio per capacity; per-host gaps; pages/s versus `hosts/delay`; false positives.

### Expected observations

* The trie is fastest on lookups; the sorted array uses several times less memory (hardware- and implementation-dependent).
* Hit ratio rises steeply for the first few thousand prefixes (short prefixes are hot).
* Zero gaps below the configured delay; throughput near `200 hosts / 1 s = 200 pages/s` when the frontier has enough hosts.
* Bloom at 1% on 1M URLs: about 10,000 false positives per million novel URLs checked.

### Break it

Seed one huge host (80% of links): throughput collapses to about 1 page/s for it while others idle; fix with a per-host cap and back-queue selection. `kill -9` the crawler and restart from the persisted frontier; count refetched pages (target under 1%).
Add a spider trap (infinite `/a/b/c/...` paths) and show a depth or URL-pattern limit stops it.

### Reflection

1. Why does the 1 request/s/host rule imply 11.6k hosts for 11.6k pages/s? 2. How do you hot-swap an immutable index with zero failed requests? 3. How would you apply a blocklist within 60 s?

### Cleanup

`kill $(jobs -p); rm -f p.csv q.csv links.csv`

---

## Lab 6 (15b.6): Collaborative editing: convergence fuzzing

### Goal

Build a central-order OT (or CRDT) text engine and prove convergence with a randomized fuzzer; find the hot-document ceiling.

### Setup

Server: per-document single writer assigns revision numbers; clients send `{client_id, client_seq, base_rev, ops}`; server transforms against ops since `base_rev`, appends, acks with `rev`, broadcasts. Dedup by `(client_id, client_seq)`.
Fuzzer: N clients (3-8), random inserts/deletes at random positions, random delivery delays and reordering, dropped acks (resend with the same `client_seq`), random reconnects. After quiescence each client writes `out/client_K.txt`.

### Tasks

1. **Fuzz.** Run seeds `1510 + i` for `i` in 0..999 (5 clients x 200 ops). Assert `sort -u out/*.txt | wc -l` is 1 and equals the server text.
2. **Replay.** Rebuild the document from snapshot plus log; compare checksum to the live state with `sdm util checksum`.
3. **Hot-doc load.** `sdm load http --url http://localhost:8500 --method POST --body-file op.json --path-file paths.txt --rps 20000 --duration 60s` against (a) 200 documents (paths over 200 ids) and (b) one document.
4. **Estimation variation.** The lesson estimates 500k ops/s inbound at 1M sessions. Recompute assuming 100 editors per document in 1% of documents (all-hands); how many documents are "hot" and what does one core of transform work allow per hot document?
5. **Faulty network.** Put `sdm proxy` with `drop_rate` 0.05 between clients and server and rerun 100 seeds.

### What to measure

Divergences across 1,000 seeds; replay checksum equality; ops/s per hot doc and for 200 docs; apply p99.

### Expected observations

* 0 divergences; resending an acked op changes nothing.
* The hot document ceiling is about one core of transform work: thousands to tens of thousands of ops/s (implementation-dependent); 200 documents scale across cores.

### Break it

Remove the tie-break rule for concurrent inserts at the same position: the fuzzer finds a divergence within a few seeds; print the minimal failing case. Deliver every op twice and confirm dedupe makes it a no-op. Kill the server mid-run and verify every acked `(client, seq)` survives restart.

### Reflection

1. Why does a central order need only TP1? 2. What is the metadata overhead of a CRDT per character and when does it matter? 3. How does the session owner fail over safely (epoch CAS)?

### Cleanup

`rm -rf out`

---

## Lab 7 (15b.7): Metrics system: bytes per sample, ingest and cardinality

### Goal

Measure compression bytes per sample under different codecs, see ingestion limits, and demonstrate the damage of a high-cardinality label.

### Setup

```sh
docker compose -f ../../infra/compose/clickhouse.yml up -d --wait
ch() { docker compose -f ../../infra/compose/clickhouse.yml exec -T clickhouse clickhouse-client --user app --password app -d app "$@"; }
sdm gen metrics --hosts 10000 --metrics 100 --interval 10s --count 60m --seed 1511 --format csv --out m.csv      # 60M rows; quick path --count 6m
ch -n -q "CREATE TABLE m_codec (ts DateTime CODEC(DoubleDelta), host LowCardinality(String), metric LowCardinality(String), value Float64 CODEC(Gorilla)) ENGINE=MergeTree ORDER BY (host, metric, ts);
          CREATE TABLE m_plain (ts DateTime, host LowCardinality(String), metric LowCardinality(String), value Float64 CODEC(NONE)) ENGINE=MergeTree ORDER BY (host, metric, ts);"
split -l 2000000 m.csv mpart_
```

Check `head -2 m.csv` for header and column order and adjust the `INSERT` (use `FORMAT CSVWithNames` if there is a header; the `ts` format may need `--date_time_input_format=best_effort`).

### Tasks

1. **Ingest.** Load both tables with 4 parallel `curl --data-binary @mpart_xx 'http://localhost:8123/?user=app&password=app&query=INSERT%20INTO%20m_codec%20FORMAT%20CSV'`; record rows/s.
2. **Bytes per sample.** `SELECT table, sum(data_compressed_bytes)/sum(rows) AS bytes_per_sample, sum(rows) FROM system.parts WHERE active GROUP BY table`.
3. **Query.** p99 across hosts for one metric over one hour; run at 1, 10, 100 concurrent clients (loop with `xargs -P`).
4. **Anomaly.** Regenerate with `--anomaly "host=h3,at=2h,len=10m,kind=spike"` and write a query that locates it.
5. **Cardinality.** Add a `request_id` label from `sdm gen users --count 1m` ids to a copy of the table and compare bytes per sample and query latency.
6. **Estimation variation.** Recompute the lesson's 10M samples/s at a 15 s interval and 50M active series; storage per day at your measured bytes per sample and head memory at 3 KB per series.

### What to measure

Rows/s; bytes/sample per codec; query percentiles by concurrency; series count and bytes/sample with the extra label.

### Expected observations

* Well under 2 bytes per sample on diurnal synthetic data with delta and Gorilla-type codecs; several times that without (approximate, data-dependent).
* The added high-cardinality label destroys compression locality and slows queries (several times).
* Ingest in the hundreds of thousands of rows/s on a laptop (hardware-dependent).

### Break it

`kill -9` the ClickHouse container (`docker kill sdm-clickhouse`) during the load; compare the committed row count and `sdm util checksum` of a re-exported range with the source file. Double-insert one batch and show the duplicates; discuss idempotent ingest (dedup token or per-batch id).

### Reflection

1. Why do percentiles not average across hosts? 2. What series limit and what behavior at the limit? 3. Why must the alert path not share resources with dashboards?

### Cleanup

`docker compose -f ../../infra/compose/clickhouse.yml down -v; rm -f m.csv mpart_*`

---

## Lab 8 (15b.8): Distributed cache and CDN: hit curves, remap, stampede

### Goal

Produce hit-ratio curves per policy, measure remap fractions per sharding scheme, and quantify the stampede with and without single-flight.

### Setup

```sh
sdm gen keys --keyspace 5m --dist zipf:0.99 --read-ratio 0.95 --count 20m --seed 1513 --no-header --out k.csv
docker compose -f ../../infra/compose/redis.yml up -d --wait
sdm backend --port 8200 --name origin & curl -s -XPOST localhost:8200/__admin/config -d '{"latency_ms":{"dist":"const","mean":50}}'
```

### Tasks

1. **Offline curves.** For policies `lru`, `lfu`, `2q`, `arc`: `sdm sim cache --policy P --capacity 50000 --trace k.csv --sweep "10000,50000,250000,1000000"`; tabulate hit ratio.
2. **Remap.** `sdm sim shard --nodes 32 --scheme S --keys 5m --add-node` for `mod`, `consistent --vnodes 128`, `rendezvous`, `jump`; record moved fraction and max/mean. Also `--remove-node 0`.
3. **Live.** A read-through cache service (Redis store) in front of the origin; load with `--path-file` built from `k.csv` at 20k rps for 3 minutes; record hit ratio and origin QPS.
4. **Stampede.** Expire one hot key while 5k rps hit it; read the origin's `GET :8200/__admin/stats` (`in_flight`, `served`) with and without single-flight.
5. **Estimation variation.** The lesson plans a 32-node cache with 2 TB for a 95% hit ratio. Recompute the origin QPS after losing 1 of 32 nodes if the working set is 2x larger than assumed.

### What to measure

Hit ratio curves; moved fraction; origin QPS; concurrent origin fetches for the hot key.

### Expected observations

* `mod`: about 97% of keys move at 32 to 33 nodes (32/33); consistent hashing about 3% (1/33); rendezvous and jump close to 3%; jump cannot remove an arbitrary node.
* 2Q and ARC at or above LRU on skewed traces with scans.
* Without single-flight the origin sees concurrency near `key rate x 50 ms = 250`; with it, 1.

### Break it

Stop one node of `redis-cluster.yml` under load and watch origin QPS and hit ratio; add admission control or a gutter pool. Reproduce the stale-set race deterministically using `sdm proxy` latency on the DB path (reader fetches old value, writer updates and deletes, reader sets stale value), then fix with a lease or version check.

### Reflection

1. Why `(N-1)/N` headroom in regions versus `1/(N+1)` for adding nodes? 2. How do versioned URLs avoid purge? 3. What belongs in the cache key and what poisons it?

### Cleanup

`kill %2; docker compose -f ../../infra/compose/redis.yml down -v; rm -f k.csv`

---

## Lab 9 (15b.9): Flash sale: inventory contention four ways

### Goal

Compare four reservation strategies on the same inventory row under a 20,000 rps spike: interactive row lock, atomic conditional update, bucketed counters, and a waiting room. Oversold must be 0 in all of them.

### Setup

```sh
docker compose -f ../../infra/compose/postgres.yml up -d --wait
pg -c "CREATE TABLE inventory (item_id int PRIMARY KEY, available int CHECK (available >= 0)); INSERT INTO inventory VALUES (1, 10000)"
pg -c "CREATE TABLE reservations (item_id int, user_id bigint, ts timestamptz DEFAULT now())"
seq 1 200000 | shuf --random-source=<(yes 1516) | sed 's#^#/v1/reserve?item=1\&user=#' > users.txt     # GNU shuf; on macOS use gshuf
sdm gen trace --kind catalog --rate-per-sec 2000 --duration 60s --seed 1515 --out base.trace
```

Implement `POST /v1/reserve?item=1&user=U` four ways: (A) `BEGIN; SELECT ... FOR UPDATE; (app check); UPDATE; INSERT; COMMIT`; (B) a single statement `UPDATE inventory SET available = available - 1 WHERE item_id=1 AND available >= 1 RETURNING available` (insert reservation in the same transaction if rows updated);
(C) 16 bucket rows with random start and fallthrough; (D) a waiting room admitting 2,000 users/s in front of B.

### Tasks

1. Spike: `sdm load http --url http://localhost:8600 --method POST --path-file users.txt --rps-profile "0s:100,5s:20000,35s:20000,40s:200" --duration 45s --warmup 3s --concurrency 2000 --report json --out A.json` for each variant (reset the table between runs).
2. Sample `SELECT count(*) FROM pg_stat_activity WHERE wait_event_type='Lock'` once per second during each run.
3. After each run check: successes equal `10000 - available`, `available >= 0`, oversold = 0, no user above the per-user limit.
4. **Estimation variation.** Per-row throughput is `1 / hold time`. Compute the ceiling for A with a 3 ms hold (333/s) and for B with a 0.3 ms hold (3,333/s); compare with your measurements. Then compute how many buckets C needs for 20,000 attempts/s.

### What to measure

Reservations/s; p50/p99 of 2xx and sold-out responses; `dropped_client`; lock waits; oversold.

### Expected observations

* A saturates in the hundreds of tx/s with a long tail and timeouts. B sustains thousands/s and sells out in seconds. C scales further until sold-out detection becomes the cost. D has the lowest DB load and best p99 for admitted users at the price of queueing.
* All four: oversold = 0.

### Break it

(1) `kill -9` the app mid-transaction under load; stock stays exact after restart. (2) Gate admissions with a Redis counter (`redis.yml`), stop the Redis primary right after acks, and measure gate drift versus DB truth (the DB predicate still prevents oversell). (3) Remove `available >= 1` from B and watch `available` go negative, then remove the CHECK as well and count oversold.

### Reflection

1. Why is the DB predicate the safety mechanism and the gate only load control? 2. How do holds that expire return to inventory without a race? 3. What is a fair waiting room and how do bots break it?

### Cleanup

`docker compose -f ../../infra/compose/postgres.yml down -v; rm -f users.txt base.trace`

---

## Lab 10 (15b.10): Multi-region: partition, conflicts and convergence

### Goal

Replicate between two Postgres "regions" with LWW and hybrid logical clocks, measure lag and convergence after a partition, and verify escrowed inventory never oversells.

### Setup

```sh
docker compose -f ../../infra/compose/postgres-shards.yml up -d --wait          # use 5501 (region A) and 5502 (region B)
for P in 5501 5502; do sdm gen users --count 1m --seed 1517 --format sql --table users | psql -h localhost -p $P -U app -d app -q; done   # check the stack's credentials in infra/README
sdm proxy --listen :5601 --upstream localhost:5502 --admin :5691 &              # A -> B replication link
sdm proxy --listen :5602 --upstream localhost:5501 --admin :5692 &              # B -> A replication link
curl -XPOST localhost:5691/faults -d '{"latency_ms":80,"jitter_ms":10}'; curl -XPOST localhost:5692/faults -d '{"latency_ms":80,"jitter_ms":10}'
```

Add `updated_hlc bigint` to `users`; replicators tail changes by `updated_hlc` and apply with `INSERT ... ON CONFLICT (id) DO UPDATE ... WHERE excluded.updated_hlc > users.updated_hlc`; skip rows whose origin is the peer (loop prevention). Add `inventory` (10,000 units split 5,000 per region) and `cart_items` as an add-wins set.

### Tasks

1. **Lag.** Drive each region with `sdm load http --method POST --path-file hot_paths.txt --rps 2000 --duration 3m` over a 10,000-user hot subset (seed 1518); measure replication lag p50/p99 (row timestamps versus apply time).
2. **Partition.** `curl -XPOST localhost:5691/faults -d '{"partition":true}'` and the mirror for 30 s while both keep writing; heal with `DELETE /faults`. Time until `COPY (SELECT * FROM users ORDER BY id) TO STDOUT | sdm util checksum -` matches in both regions.
3. **Conflicts.** Count writes lost under LWW (from the write logs, the older of each conflicting pair).
4. **Escrow.** During the partition each region sells until its 5,000 quota; verify the sum of sold across regions never exceeds 10,000 at any sampled second.
5. **Carts.** Add items in both regions during the partition; after heal no cart add is lost (add-wins set).
6. **Estimation variation.** Recompute `(N-1)/N` capacity headroom for 4 regions and for 2; and the RTT cost of a synchronous commit to the nearest other region at 80 ms versus 170 ms.

### What to measure

Lag p50/p99; convergence time; LWW losses; inventory sold per region and in total; cart adds lost; unavailability window in the region-loss test.

### Expected observations

* Lag near the injected latency plus apply time (about 80-150 ms); convergence within seconds of heal proportional to the backlog; checksums equal; total sold at most 10,000.
* Headroom: 3 regions run at most 66.7% busy; 4 regions 75%; 2 regions 50%.

### Break it

(1) Remove loop prevention and watch the write storm. (2) Skew region B's clock by +5 s and show LWW discarding correct writes, then switch to an HLC. (3) Stop region A (API and database) under load: measure the unavailability window for clients with a health-checked endpoint list and count writes acknowledged by A but absent from B (the RPO), then reconcile on A's return.

### Reflection

1. Which data classes can use LWW, which need escrow, which need a single home? 2. What does the home-promotion epoch fence? 3. Which failures does replication not protect against (corruption, bad deploy)?

### Cleanup

`kill %1 %2; docker compose -f ../../infra/compose/postgres-shards.yml down -v`

---

## Tool requests

* `sdm gen geo --count N --bbox ... --hotspots K --drift`: coordinates for Lab 2 without awk mapping tricks.
* `sdm load http --body-template FILE` with `{{counter}}`/`{{rand}}` placeholders (payments, ops and reservations need unique ids per request, currently built with path files).
* `sdm load ws` for editing sessions (Lab 6) and `--fuzz` helpers for randomized op sequences with seeds.
* `sdm sim cache --emit-misses FILE` so tiers can be chained (Lab 3, Lab 8).
* `sdm sim` mode for hold-time contention: `sdm sim queue --service-dist const --servers 1` exists; add an explicit "row lock" model with hold time and arrivals to confirm the `1/t_h` ceiling.
* `sdm util checksum --stdin-lines` per-key mode to localize divergent rows in Lab 10.
* `sdm gen trace --kind payments --dup-rate 0.2` to produce duplicate idempotency keys without awk.
