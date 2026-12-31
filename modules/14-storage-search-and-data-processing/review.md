# Module 14 review: self-check and interview prompts

Answer each question aloud or in writing before opening the answer. Score yourself: 2 = complete and correct without peeking, 1 =
right idea, missing a mechanism or number, 0 = needed the answer. 22 questions, 44 points; below 34 means rereading the
sections named in brackets.

## Part A: Self-check questions

**1. Why can an object store not support a rename-based commit protocol, and what do table formats do instead?** [3.1, 6]
<details><summary>Answer</summary>
Object stores have no atomic rename: it is COPY then DELETE, cost proportional to size, and observable half-done across many keys.
Table formats (Delta, Iceberg, Hudi) write immutable data files, then atomically publish a new table version by put-if-absent of the
next log entry or a catalog compare-and-swap. Readers pin a version, so they see all of a commit or none.
</details>

**2. What guarantees does S3 give for a PUT, a LIST after a PUT, and an overwrite?** [3.1]
<details><summary>Answer</summary>
A PUT of one key is atomic (all or nothing). Since December 2020, S3 gives strong read-after-write consistency for new objects,
overwrites, deletes and LIST. There are no multi-key transactions. Other S3-compatible stores differ; verify before relying on it.
</details>

**3. Derive the part size for a 5 TiB upload, and explain what incomplete multipart uploads cost.** [3.2]
<details><summary>Answer</summary>
Max 10,000 parts, so part size is at least `5 TiB / 10,000 = 524 MiB`. In general `max(5 MiB, ceil(size/10,000))`. Incomplete uploads
store the uploaded parts, are billed, and do not appear in normal listings; add a lifecycle rule to abort them after N days.
</details>

**4. What does a presigned URL bind, and what can it not enforce?** [3.2]
<details><summary>Answer</summary>
It binds the method, bucket and key, expiry and signed headers (such as Content-Type), via a signature over those fields. It is a bearer
credential: anyone holding it can perform that operation until expiry (SigV4 maximum 7 days; use minutes for uploads). A plain
presigned PUT cannot enforce body size; use a POST policy with `content-length-range` or verify and delete afterward. The server
must choose the key.
</details>

**5. Compare 3x replication with RS(10,4): overhead, tolerated losses, repair and degraded reads, and the biggest caveat.** [3.3]
<details><summary>Answer</summary>
3.0x versus 1.4x overhead; 2 versus 4 tolerated losses. RS repair and degraded reads read `k` fragments from `k` nodes and decode
(network and CPU amplification), and small objects are inefficient. On paper RS(10,4) is about 10^5 safer per group; the caveat is
the independence assumption: correlated failures and operator error dominate, so use failure-domain placement, versioning and
cross-region copies.
</details>

**6. Why is a columnar engine faster for `avg(latency) group by country`? Name four mechanisms.** [4.1, 5]
<details><summary>Answer</summary>
Reads only the needed columns (projection); higher compression (same-type, low-entropy, sorted runs: dictionary, RLE, delta);
sparse index and min/max pruning skip granules or row groups; vectorized execution processes blocks of values per operator
using SIMD and fewer virtual calls. Together: 10-1,000x less I/O and CPU per row.
</details>

**7. What decides whether Parquet row-group skipping works?** [4.2]
<details><summary>Answer</summary>
Min/max statistics per column chunk only prune if data is sorted or clustered by the filter column. With random distribution
every row group spans the whole range. Also file and row-group size (128 MB-1 GB) matter; small files add open and footer costs.
</details>

**8. Explain MergeTree parts, granules and merges, and what "too many parts" means.** [5]
<details><summary>Answer</summary>
Each insert writes an immutable part sorted by `ORDER BY`; a sparse index keeps one entry per 8,192-row granule; background merges
combine parts. If inserts arrive faster than merges (typically single-row inserts), the part count in a partition grows; ClickHouse
throttles then rejects inserts. Fix with batching (tens of thousands to a million rows), async inserts, and sensible partitioning.
</details>

**9. How do you pick an `ORDER BY` key, and what are updates like in ClickHouse?** [5]
<details><summary>Answer</summary>
Lead with low-cardinality columns that nearly all queries filter on, then the time column, then higher-cardinality columns. Updates and
deletes are asynchronous mutations that rewrite parts; model corrections as new rows with `ReplacingMergeTree` or collapsing
engines, which deduplicate at merge time, so exact reads need `FINAL` or defensive aggregation.
</details>

**10. When is Postgres still the right analytics store?** [5, 14]
<details><summary>Answer</summary>
Under roughly 100M rows with partitioning, indexes and parallel query, low concurrency of scans, and a preference for one system and
transactional consistency with the source. Move on when `EXPLAIN (ANALYZE, BUFFERS)` shows the scan itself is the cost
(roughly 500M-1B rows) or heavy scans must not affect OLTP. Measure first.
</details>

**11. Walk through how a document becomes searchable in Elasticsearch, and what the 1-second figure means.** [7.3]
<details><summary>Answer</summary>
The document goes to the primary shard chosen by `hash(routing) mod primaries`, into an in-memory buffer and the translog (fsynced
per request by default). A refresh (default 1 s) writes the buffer as a new immutable segment that becomes searchable without
fsync; flush commits segments and truncates the translog. So it is near-real-time, not immediate. Bulk loads set
`refresh_interval: -1` then restore it.
</details>

**12. Why can the primary shard count not be changed in place, and what is the consequence of over-sharding?** [7.3]
<details><summary>Answer</summary>
Routing is `hash mod N`; changing `N` would remap documents (split and shrink APIs create new indexes). Over-sharding wastes heap and
cluster-state memory per shard and makes every query touch many shards (tail latency amplification); target 10-50 GB shards and
low hundreds of shards per node at most.
</details>

**13. State BM25, explain `k1` and `b`, and why it beats raw TF-IDF.** [7.2]
<details><summary>Answer</summary>
`score = sum IDF(t) x tf (k1+1)/(tf + k1 (1 - b + b |d|/avgdl))`. `k1` saturates term frequency (contribution tends to `IDF x (k1+1)`),
`b` controls length normalization. TF-IDF grows linearly in tf, letting repeated-word documents dominate; BM25 caps that and
normalizes length. For short fields like titles use a smaller `b`.
</details>

**14. Why is dual-writing to the database and the search index wrong, and what replaces it?** [10.4, 18]
<details><summary>Answer</summary>
Either write can fail or reorder, and the two stores silently diverge. Use CDC (logical decoding) or a transactional outbox, with
idempotent indexing by document id and version, a periodic diff and repair, and a rebuild path.
</details>

**15. Define event time, processing time, watermark and allowed lateness; what happens to an event behind the watermark?** [10.1]
<details><summary>Answer</summary>
Event time is when it happened; processing time when the system saw it. The watermark estimates "no events older than W will arrive";
heuristic `W = max_event_time - allowed_lateness`. Behind the watermark an event is late: drop and count, emit a correction (needs
upserts), or send to a side output for batch repair. Lateness trades result delay against completeness.
</details>

**16. What does "exactly-once" mean in stream processing, and what must the sink do?** [10.2]
<details><summary>Answer</summary>
Internal at-least-once with state snapshots plus input offsets gives exactly-once state effects. End to end needs a cooperating sink:
idempotent upserts by deterministic key, a transactional commit tied to the checkpoint, or consumer-side dedup. Claiming
exactly-once delivery over an unreliable network is wrong; ask what happens when the ack is lost.
</details>

**17. List the rules that make a batch job safe to retry and backfill.** [9.2]
<details><summary>Answer</summary>
Idempotent (overwrite a deterministic output); parameterized by the logical data interval, never `now()`; partitioned inputs and
outputs; atomic publish; data-dependent triggers rather than clock guesses. Plus a plan for late data (trailing window reprocess,
sealing, or correction path).
</details>

**18. What are the hazards of CDC, and how do you protect the primary?** [10.4]
<details><summary>Answer</summary>
A stalled consumer pins WAL via its replication slot until the primary's disk fills; set `max_slot_wal_keep_size` and alert on slot
lag. Snapshot-plus-stream stitching needs the recorded LSN; schema changes break consumers (use a registry); delivery is
at-least-once so sinks must be idempotent and apply in order per key.
</details>

**19. Compare Bloom, HyperLogLog and count-min: question answered, error type, mergeability, memory formula.** [11.2]
<details><summary>Answer</summary>
Bloom: membership, false positives only, merge by OR, `1.44 log2(1/p)` bits per key (9.6 at 1%). HLL: distinct count, relative
error `1.04/sqrt(m)`, merge by register max, 12 KB at 0.81%. Count-min: frequency, overestimates up to `eps N` with probability `1 - delta`,
merge by adding tables, `ceil(e/eps) x ceil(ln(1/delta))` counters. None supports exact answers; HLL cannot intersect, Bloom
cannot delete.
</details>

**20. Why must geohash radius search query neighbor cells, and what is the recipe?** [11.3]
<details><summary>Answer</summary>
Nearby points can lie across a cell edge and share no prefix (the equator and prime meridian are extreme cases). Recipe: cover
the region with cells at a precision whose cell is at least the radius, fetch candidates for the cell and its 8 neighbors (or the
covering cells), then filter by true distance. S2 and H3 formalize covering and neighbors.
</details>

**21. What dominates the cost of a time-series database, and what is the rule for labels?** [8]
<details><summary>Answer</summary>
Active series cardinality (product of label value counts) drives memory (1-3 KB per series) and index size; ingestion volume is
cheap thanks to delta-of-delta and XOR compression (about 1.4 bytes per sample). Labels must have bounded small cardinality;
unbounded ids go to logs, traces or OLAP.
</details>

**22. What does "every serving store must be rebuildable" imply operationally?** [2, 18]
<details><summary>Answer</summary>
You must be able to drop a derived store (search, OLAP, cache) and recreate it from the system of record or log within a stated
time. That requires retained source data (log retention or landed files), idempotent loaders, an alias or pointer swap, and a
tested measurement of rebuild time which becomes the recovery time objective for that store.
</details>

---

## Part B: Interview prompts and scoring rubric

Time-box each to 35-45 minutes. Talk through requirements, estimation, API, data model, architecture, then failure and scale. Use
the rubric afterward; record the score.

**Prompt 1: Typeahead for 100M queries per day.** Suggest completions as the user types, p99 under 60 ms, trending queries
reflected within 15 minutes.
**Prompt 2: Clickstream analytics with a dashboard at 1 s freshness** (100M events/day, 20x bursts), plus an exact nightly report that
must reconcile.
**Prompt 3: Design Dropbox-style upload and processing**: 10 GB files, resumable on flaky networks, virus scan and thumbnails, dedup.
**Prompt 4: Nearby friends or proximity search** for 50M users who move every 30 seconds, show friends within 5 km.

Rubric (0-4 per row; 32 total; 24+ is a strong answer):

| Dimension | 0-1 | 2 | 3-4 |
|---|---|---|---|
| Requirements and numbers | No numbers | QPS and storage estimated | Peak factors, bytes per unit, derived ratios (read/write, hot set), uses ceilings to justify one node versus many |
| Store choice from access patterns | Names products | Chooses per pattern with reasons | States why alternatives fail (numbers), names what is derived and rebuildable |
| Data movement and consistency | Dual writes, hand-waves | CDC or log with ordering | Idempotency, event time, late data, reconciliation, lag budgets |
| Specific mechanisms | Buzzwords | Explains one mechanism (shards, parts, multipart, geohash) | Explains mechanism and its failure mode with numbers (skew, too many parts, hot prefix, border cells) |
| Failure analysis | Happy path only | Single-node failure | Slow dependency, overload, backfill, thundering herd after recovery, cost of rebuild |
| Trade-offs | One design | Two options compared | Decision criteria tied to requirements and a statement of what would change the decision |
| Operability and cost | None | Metrics named | SLOs, alerts with thresholds, dominant cost term and its sensitivity |
| Communication | Rambling | Structured | Diagram, driving the interviewer, summarizing risks and open questions |

Hints for graders:

* Prompt 1: expect prefix-keyed top-K precomputation (trie, FST or edge n-grams), caches for short prefixes (Zipf), query log
  aggregation with a stream/batch split, client debounce, p99 budget split across tiers, and a freshness path for trending.
  Red flag: querying the main database per keystroke.
* Prompt 2: expect OLAP store with batched inserts, rollups with mergeable states, idempotent sinks, watermark discussion, batch
  reconciliation with tolerance, burst absorption by the log. Red flag: claiming exactly-once with no sink contract.
* Prompt 3: expect presigned multipart direct to object storage, resumable state, content-addressed chunks with content-defined
  chunking for dedup and its privacy caveat, queue per job class, lifecycle and cost. Red flag: proxying bytes through app servers.
* Prompt 4: expect write-heavy location updates (50M / 30 s is about 1.7M updates per second), in-memory geo-index (cell to set of
  users) with TTL, fan-out only to online friends, cell-neighbor queries and distance filtering, privacy considerations. Red flag:
  persisting every location update in the primary database.
