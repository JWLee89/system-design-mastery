# Module 14 drills: estimation and reasoning

Sixteen drills. Attempt each on paper with a timer (5-10 minutes for estimation, 5 for reasoning), then open the answer. Every
number in an answer was computed twice; if yours differs by more than rounding, find out why before moving on. Assumed prices
and rates are stated in each drill and are illustrative; recompute from current price lists in real work.

---

## Drill 1: Multipart sizing

A client uploads a 1 TiB backup to S3-style storage. Part cap: 10,000 parts, minimum 5 MiB. (a) What is the smallest legal part
size? (b) You choose 128 MiB parts: how many parts and requests? (c) The uplink is 1 Gbit/s: single-stream time versus 8
parallel streams assuming perfect scaling. (d) A part fails at 99% completion of the upload; how much is re-sent?

<details><summary>Answer</summary>

(a) `2^40 / 10,000 = 109,951,163 B = 104.86 MiB`, so at least 105 MiB (round up to a convenient 128 MiB).
(b) `2^40 / 2^27 = 8,192` parts. Requests: 1 create + 8,192 part uploads + 1 complete = 8,194 (plus retries).
(c) `2^40 B x 8 / 10^9 bit/s = 8,796 s = 2.44 h` if the link is the bottleneck. The link caps the transfer at 2.44 h however many
streams you use; parallelism only helps when a single stream (TCP window, per-connection throttling, server latency) cannot fill
the pipe. Eight streams reach the same 2.44 h only if each stream alone is limited to about 125 Mbit/s.
(d) Only that part: 128 MiB at 1 Gbit/s is 1.07 s. With a naive single PUT you would resend everything: 2.44 h. That ratio is
why multipart exists.
</details>

---

## Drill 2: Durability, three schemes

Assume disk annual failure rate `lambda = 2%`, repair window `w = 1 day`, independent failures, `p = lambda * w / 365 = 5.479e-5`.
Use `P(loss per group-year) ~ n * lambda * C(n-1, m) * p^m` for a code that tolerates `m` losses among `n` fragments
(for 3x replication, `n = 3, m = 2`). Compute it for 3x replication, RS(6,3), RS(10,4) and RS(12,4), and the storage overhead of
each. Then state which assumption is most fragile.

<details><summary>Answer</summary>

* 3x: `3 x 0.02 x 1 x p^2 = 0.06 x 3.002e-9 = 1.8e-10`, overhead 3.0x.
* RS(6,3): `n=9`: `9 x 0.02 x C(8,3)=56 x p^3 (1.645e-13) = 1.66e-12`, overhead 9/6 = 1.5x.
* RS(10,4): `n=14`: `14 x 0.02 x C(13,4)=715 x p^4 (9.01e-18) = 1.80e-15`, overhead 1.4x.
* RS(12,4): `n=16`: `16 x 0.02 x C(15,4)=1,365 x 9.01e-18 = 3.94e-15`, overhead 16/12 = 1.33x.

All coded schemes are 100-100,000x safer on paper than 3x at lower overhead; RS(12,4) trades a 2x worse loss probability than
RS(10,4) for a 5% lower overhead. The fragile assumption is independence: correlated failures (a rack, a firmware bug, a bad
batch of drives, an operator running `delete`) dominate real loss, which is why placement across failure domains, versioning
and cross-region copies exist. Also the repair window enters as `w^m`: doubling it costs 4x for replication, 16x for `m = 4`.
</details>

---

## Drill 3: Tiny objects

You must store 1 billion 4 KB thumbnails. PUT costs $0.005 per 1,000 requests, GET $0.0004 per 1,000, storage $0.023 per GB-month.
Each thumbnail is read 10 times a month. Compare (a) one object per thumbnail and (b) bundling into 128 MB packs (4 TB total
bundle count) read via range requests. Report one-time write cost, monthly read-request cost and storage.

<details><summary>Answer</summary>

Total data: `10^9 x 4 KB = 4 TB` (decimal), storage `4,000 GB x 0.023 = $92/month` in both designs.
(a) PUTs: `10^9 / 1000 x 0.005 = $5,000` once. GETs: `10^10 reads / 1000 x 0.0004 = $4,000` per month: more than 43x the
storage bill.
(b) Packs: `4 TB / 128 MB = 31,250` objects, PUT cost `$0.16`. Reads are range GETs, still 10^10 requests a month, so the read
cost is the same `$4,000` unless you cache or batch reads. The lesson: bundling kills the write bill and metadata overhead, but
per-request read fees need a cache or CDN in front (a 95% hit ratio cuts them to $200). You must also maintain an index from
thumbnail id to `(pack, offset, length)`: 10^9 entries x about 24 B is about 24 GB, which belongs in a KV store.
</details>

---

## Drill 4: Row versus column scan

`events` has 100M rows of about 100 B each. Query: average `latency_ms` by `country` for one hour. Columns read: `ts` (8 B),
`country` (stored as 1 B dictionary code), `latency_ms` (4 B). Assume a 24-hour table sorted by `ts`, a scan rate of 2 GB/s,
and compression of 8x for the columns read. Estimate bytes and time for a row store full scan and for a columnar store with
granule pruning on `ts`.

<details><summary>Answer</summary>

Row store full scan: `100M x 100 B = 10 GB`, `10 / 2 = 5 s` (and a B-tree on `ts` would turn this into random heap reads, still
about 1/24 of rows but far from sequential: typically no better than 1-3 s).
Columnar: 13 B per row x 100M = 1.3 GB raw for the three columns; after sorted-by-`ts` pruning only 1/24 of granules are
relevant: `1.3 GB / 24 = 54 MB` raw, `54 / 8 = 6.8 MB` compressed from disk; at 2 GB/s that is 3-4 ms plus decompression and
aggregation of about 4.2M rows, so tens of milliseconds in total. Ratio vs row scan: 5 s versus about 30 ms is about 150x.
The error in this estimate is dominated by the 2 GB/s assumption and whether the data is cached; the byte ratio, `10 GB / 6.8 MB
= about 1,470x`, bounds the best case.
</details>

---

## Drill 5: Granule arithmetic

ClickHouse table, 100M rows, default granule 8,192 rows, `ORDER BY (event_type, toStartOfHour(ts), user_id)`, 5 event types
equally frequent, data spans 24 hours. (a) How many primary-index entries? (b) For `WHERE event_type = 'purchase' AND ts` in
one hour, how many granules and rows are read at best? (c) For `WHERE user_id = 42` alone?

<details><summary>Answer</summary>

(a) `100M / 8,192 = 12,207` entries (about 12.2k; the index holds one mark per granule, a few hundred KB).
(b) Rows for one type: 20M, for one hour of 24: `20M / 24 = 833,333` rows. Granules: `833,333 / 8,192 = 101.7`, so about 102
granules (plus at most 1-2 boundary granules), reading about 835k rows, 0.8% of the table.
(c) `user_id` is the third key column, so the index cannot binary-search on it globally; it can only exclude granules whose
`user_id` range cannot contain 42, run by run. Within each of the 5 x 24 = 120 `(event_type, hour)` runs the rows are sorted by
`user_id`, so user 42's rows are contiguous. Assuming 100,000 users, that is about 8 rows per run, which fits in 1-2 granules: expect about
120-240 granules (1-2 per run) instead of 12,207, but ClickHouse's generic exclusion search walks every run's marks and is less
efficient than a prefix search, so measure with `EXPLAIN indexes = 1`. If lookups by user are a major pattern, add a second table
or a projection ordered by `user_id`.
</details>

---

## Drill 6: Shard count for the catalog

5M products, 2 KB per document, index overhead 2.5x, one replica, target shard size 10-30 GB, planned 3x growth over two
years. Pick the primary shard count and say why. Then compute the coordinator work for `from=9990, size=10` on 5 shards.

<details><summary>Answer</summary>

Primary data: `5M x 2 KB = 10 GB`; with overhead `25 GB` of index. With 3x growth: 75 GB. At a 30 GB ceiling and 10 GB floor
choose 3 primaries now: 8.3 GB each today (slightly under the 10 GB floor, acceptable) growing to 25 GB each. One replica
doubles to 6 shard copies and 150 GB at the end. One primary would hold 25 GB today and breach 30 GB within a year with no
way to split in place (`mod N` routing). Deep pagination: each of 5 shards returns its top `9,990 + 10 = 10,000` (id, score)
pairs, so the coordinator receives and merges `5 x 10,000 = 50,000` entries to return 10; cost scales with shards x depth,
which is why `index.max_result_window` is 10,000 and `search_after` exists.
</details>

---

## Drill 7: BM25 by hand

`N = 1,000,000`. Term A has `df = 1,000`; term B has `df = 500,000`. Lucene IDF is `ln(1 + (N - df + 0.5)/(df + 0.5))`. With `k1 = 1.2`,
`b = 0.75` and a document of exactly average length, compute the TF component `tf (k1+1)/(tf + k1)` for `tf` = 1, 3, 10, 50 and its
limit, and the score of a document with `tf = 3` for A versus `tf = 50` for B.

<details><summary>Answer</summary>

IDF(A) = `ln(1 + 999,000.5/1,000.5) = ln(999.5) = 6.907`. IDF(B) = `ln(1 + 500,000.5/500,000.5) = ln 2 = 0.693`.
TF component (dl = avgdl so the bracket is `tf + 1.2`): tf=1: `2.2/2.2 = 1.000`; tf=3: `6.6/4.2 = 1.571`; tf=10: `22/11.2 = 1.964`;
tf=50: `110/51.2 = 2.148`; limit as tf grows: `k1 + 1 = 2.2`.
Document 1: A at tf=3: `6.907 x 1.571 = 10.85`. Document 2: B at tf=50: `0.693 x 2.148 = 1.49`. The rare term with three
mentions beats the common term with fifty by more than 7x: saturation plus IDF at work. Plain TF-IDF (linear tf) would score
`0.693 x 50 = 34.7` against `6.9 x 3 = 20.7` for the same pair and let the spammy document win.
</details>

---

## Drill 8: Sketch sizing

(a) HyperLogLog standard error `1.04/sqrt(m)`. What `m` and memory (6-bit registers) give 1% error? What do `m = 2^12` and `m = 2^14`
give? (b) You are told the estimate is 10.0M for a day; give the 95% interval at `m = 2^14`. (c) Count-min with `eps = 0.001`,
`delta = 0.01`: dimensions, memory (4-byte counters), and the guaranteed bound on a 1B-event stream; is it useful for detecting
keys above 1% of traffic?

<details><summary>Answer</summary>

(a) `m >= (1.04/0.01)^2 = 10,816`; powers of two: `2^14 = 16,384` (0.81%). `2^12 = 4,096`: 1.625%, `4,096 x 6 bits = 3 KB`.
`2^14`: `16,384 x 6 bits = 12,288 B = 12 KB`.
(b) sigma = 0.81%; 95% is about 2 sigma = 1.6%: `10.0M +/- 0.16M` = 9.84M to 10.16M.
(c) `w = ceil(e/0.001) = 2,719`, `d = ceil(ln 100) = 5`; `2,719 x 5 x 4 B = 54 KB`. Overcount bound `eps x N = 0.001 x 10^9 = 10^6`
with 99% probability. A key above 1% of traffic has at least `10^7` events, so an overcount of at most 10^6 is at most 10% of
its true count: useful for heavy hitters; useless for keys with counts around 10^5 or lower. Pair with a candidate heap since
the sketch cannot enumerate keys.
</details>

---

## Drill 9: Bloom filter for a crawler

A crawler tracks 10B seen URLs. Size a Bloom filter at 1% and 0.1% false-positive rate; compare with storing 8-byte hashes
exactly. What does a false positive cost, and how many hash probes?

<details><summary>Answer</summary>

Bits per key: 1%: `-ln 0.01/(ln 2)^2 = 9.585`; 0.1%: `14.378`. 10B keys: 1%: `95.85 Gbit = 11.98 GB`, `k = round(9.585 x 0.693) = 7`;
0.1%: `143.8 Gbit = 17.97 GB`, `k = 10`. Exact 8-byte hashes: `80 GB` minimum (plus hash-table overhead 1.5-2x: 120-160 GB, and
at 64-bit hash width the collision probability at 10^10 items is about `n^2/2^65 = 2.7` expected colliding pairs, so even
the "exact" set is slightly approximate). A false positive means a never-seen URL is skipped: at 1% the crawler loses 1 URL
in 100 forever; at 0.1% it loses 1 in 1,000. That is usually acceptable for a crawler; it would not be for deduplicating
payments (there a "yes" must be confirmed against the real store). Each query does 7-10 random memory accesses: at
12-18 GB the filter does not fit in cache, so budget about 7-10 cache misses, roughly 0.7-1 microsecond per lookup.
</details>

---

## Drill 10: Watermark choice

Using the Lab 4 data: 1,000 events/s, per-minute windows, at lateness 0 / 5 s / 30 s / 120 s the late fractions were 3.9% /
0.87% / 0.44% / 0%. (a) A dashboard must be at most 20 s stale after window end. Which lateness can you choose, and how many
events per day are late at 100M events per day? (b) How do you recover the late events' effect on the dashboard?

<details><summary>Answer</summary>

(a) Result delay is at least the lateness, so 0 or 5 s meet the 20 s budget; choose 5 s (0 s drops 3.9%). Late at 5 s:
`0.87% x 100M = 870,000` events per day. (b) Emit a correction (upsert keyed by `(window_start, key)`) when a late event arrives
within the dedicated correction horizon, or send it to a side output and let the nightly batch recompute the day exactly; the
reconciliation job checks that the corrected stream total equals the batch within tolerance. Without either, the dashboard
undercounts by about 0.9% in this model, which is inside a 1% tolerance but would be noticed by finance.
</details>

---

## Drill 11: Exactly-once replay cost

A stream job checkpoints every 10 s at 5,000 events/s and writes to an OLAP table with `INSERT`. It crashes just before a checkpoint
completes. (a) How many events are reprocessed? (b) What does that do to a count if the sink is append-only? (c) Give two sink
designs that make the final result exact.

<details><summary>Answer</summary>

(a) Up to the whole interval: `10 s x 5,000/s = 50,000` events (average 25,000 if crash times are uniform within the
interval). (b) Those events are counted twice: the totals are inflated by up to 50,000 per crash. (c) (1) Idempotent upsert keyed by
`(window_start, country, event_type)`; re-emitting the same window overwrites the same row (a `ReplacingMergeTree` or
`INSERT ... ON CONFLICT DO UPDATE`). (2) Transactional sink coupled to the checkpoint: pre-commit with the checkpoint, commit when it
completes; on recovery, abort the uncommitted transaction. Cost: end-to-end latency at least the checkpoint interval. A third
option is consumer-side dedup by unique event id with bounded state.
</details>

---

## Drill 12: Time-series cardinality

`http_requests{host, route, status}`: 1,000 hosts, 50 routes, 8 statuses. Memory per active series about 2 KB. (a) Series count
and head memory. (b) Someone adds a `pod` label with 20 values per host-lifetime and it doubles with each deploy for 10 deploys
in the retention window. (c) Someone adds `user_id`. Evaluate each.

<details><summary>Answer</summary>

(a) `1,000 x 50 x 8 = 400,000` series; `400,000 x 2 KB = 800 MB`. Note: real series count is lower because not every host serves
every route, but plan for the product.
(b) Pods are not multiplied across hosts; assume each host has 20 live pods in a window: `400,000 x 20 = 8M` series, 16 GB. With
churn (10 deploys in the window, new pod names each time) series in the index grow to `8M x 10 = 80M` over the window though
only 8M are active; the index and compaction cost grows, so alert on series churn, not just on active series.
(c) With 10M user ids the potential series is `4 x 10^12`; even a tiny active fraction destroys ingest. Per-user data belongs in
logs, traces or an OLAP store with `user_id` as a column.
</details>

---

## Drill 13: Geohash search sizing

Find places within 2 km. At the equator, precision 5 cells are 4.9 km x 4.9 km and precision 6 are 1.2 km x 0.61 km. (a) With
precision 5 and the 9-cell recipe, what area is fetched versus the circle's area? (b) With precision 6, how many cells in each
direction do you need and what is the candidate ratio? (c) Which do you pick?

<details><summary>Answer</summary>

Circle: `pi x 2^2 = 12.57 km^2`.
(a) Nine cells: `9 x 4.9 x 4.9 = 216.1 km^2`, candidate-to-result area ratio `216.1/12.57 = 17.2` (assuming uniform density). The 9-cell
recipe is valid because the 4.9 km cell exceeds the radius in both dimensions.
(b) Precision 6 cells are 1.2 km wide and 0.61 km tall. Cover 2 km each way: `ceil(2/1.2) = 2` cells east and west (5 wide) and
`ceil(2/0.61) = 4` cells north and south (9 tall), a `5 x 9 = 45` cell block: `45 x 1.2 x 0.61 = 32.9 km^2`, ratio `32.9/12.57 = 2.6`.
(A square 9 x 9 block would be 59.3 km^2, ratio 4.7, and is wasteful.) Fewer candidates, but 45 prefix lookups instead of 9.
(c) If each lookup is a KV range scan costing about 1 ms, 9 lookups beat 45-81; if candidate filtering (haversine on 17x
as many rows) dominates, finer cells win. Density decides: at 10 places per km^2 the precision-5 recipe fetches about 2,160
candidates; at 10,000 per km^2 (dense city) it fetches 2.2M, and you need finer cells or a quadtree. Measure both (Lab 6).
</details>

---

## Drill 14: CDN and egress

A video site delivers 500 TB per month. Byte hit ratio at the edge is 92%. (a) Average delivered bandwidth. (b) Origin traffic
(bytes and bandwidth). (c) How does moving the hit ratio to 95% change the origin load? (d) Why is request hit ratio not the
right metric?

<details><summary>Answer</summary>

(a) `500 TB / (30 x 86,400 s) = 500e12 / 2.592e6 = 192.9 MB/s = 1.54 Gbit/s` average (peak at 3x: about 4.6 Gbit/s).
(b) Misses: `8% x 500 TB = 40 TB`; `40e12/2.592e6 = 15.4 MB/s = 123 Mbit/s` average.
(c) At 95%: 25 TB, 9.6 MB/s = 77 Mbit/s: a 37.5% reduction in origin traffic from three points of hit ratio, because origin load is
proportional to the miss ratio `(1 - h)`: `5/8 = 0.625`. (d) A cache can have a 99% request hit ratio on small thumbnails and
miss every large video segment; egress and origin cost follow bytes, not requests.
</details>

---

## Drill 15: Skew in a batch job

A group-by over 1B records and 1,000 reducers; one key (`country = 'US'`) holds 40% of the records. (a) Records per reducer if the
rest is uniform. (b) Slowdown relative to ideal. (c) Salting with 100 salts. (d) Alternatives to salting.

<details><summary>Answer</summary>

(a) The hot key goes to one reducer: `0.4 x 10^9 = 400M` records. Other 999 reducers share 600M: about 600,600 each.
(b) The job finishes when the slowest reducer does: `400M / 600,600 = 666x` the average reducer's work (ideal balanced load is 1M
per reducer, so 400x the ideal). (c) With 100 salts `key#0..key#99` the hot key spreads to 100 reducers with 4M each (6.7x the
average of the others, 4x the ideal); then re-aggregate 100 partial results per key in a cheap second stage. Choose the salt
count so the hot partitions are comparable to the others; 400 salts would give 1M each. (d) Map-side combining (partial
aggregation before the shuffle, which for a count collapses US to at most one record per mapper), a broadcast join if a join
caused the skew, and handling the hot key separately in an isolated path.
</details>

---

## Drill 16: Redraw from memory (diagram drill)

Without looking, draw (a) the multipart upload sequence among client, API and object store; (b) the data plane of module 14
(sources, log, stream, batch, serving stores) labeling which stores are rebuildable; (c) the ClickHouse insert-merge lifecycle
for parts. Then write the five invariants of a good batch job.

<details><summary>Answer</summary>

(a) The API creates the multipart upload, returns upload id, part size and presigned URLs; the client PUTs parts directly to the
object store (parallel, retried individually, ETags returned); the client calls complete with the ordered part list; the API
completes the multipart upload, verifies size and checksum, then enqueues processing. Bytes never pass through the API tier.
(b) Sources (OLTP via CDC, apps via events, uploads) feed a log and an object store; the log feeds stream processing and batch
landing; batch jobs and stream jobs both write to the OLAP store; the log or CDC feeds the search index; the OLAP store feeds
dashboards. The OLTP database and object storage (and the log, within retention) are systems of record; OLAP, search, cache and
CDN are derived and must be rebuildable.
(c) Each insert writes an immutable sorted part; background merges combine parts within a partition into bigger parts; the part
count is bounded by merge throughput; too many parts throttle and then reject inserts; partitions allow dropping old data as
metadata-only operations.
Invariants: idempotent; parameterized by the logical data interval and not the clock; partitioned inputs and outputs; atomic
publish; data-dependent triggers instead of "02:00 should be enough".
</details>
