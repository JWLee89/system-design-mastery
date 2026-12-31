# Module 14: Storage, Search, Streaming and Batch Building Blocks

Most system design interviews, and most real architecture reviews, reduce to the same move: the primary
database cannot do this job well, so which specialized component should? Blob bytes go to object storage.
"Count distinct users by day by country over 100 billion rows" goes to a columnar engine. "Find red running
shoes" goes to an inverted index. "Is this URL already crawled?" goes to a Bloom filter. "Recompute yesterday
correctly, and approximate today quickly, and prove they agree" is a batch plus stream pipeline. This module
is the catalog of those components: the mechanism inside each, the numbers that size it, the way each one
fails, and the arithmetic that tells you when it is worth its operational cost.

Companion files (written alongside this lesson): `labs.md` (six core labs plus extras), `project.md` (an
analytics and search backend for an e-commerce site), `drills.md`, `review.md`.

## 1. Why it matters, and what goes wrong without it

Using one general-purpose database for everything works until a specific workload crosses a specific line.
Each line has a number:

* **Blobs in the OLTP database.** A 2 MB image in a Postgres `bytea` column is TOASTed, copied through the WAL,
  replicated to every replica, included in every base backup, and pulled through shared buffers, evicting hot
  rows. 10 million such rows is 20 TB of WAL-protected data. Object storage costs roughly one tenth as much
  per GB-month (approximate; check current price lists) and does not touch your transaction path.
* **Analytics on the OLTP store.** `SELECT country, count(distinct user_id) FROM events WHERE ts > now() - '7d'`
  over a 100M-row heap table reads every column of every qualifying row (row-oriented pages), takes tens of
  seconds to minutes, and competes with checkout transactions for I/O and buffer cache. A columnar engine reads
  only the 3 columns it needs, compressed 5-20x, and finishes in well under a second on the same hardware class.
* **`LIKE '%shoe%'` for search.** A leading-wildcard pattern cannot use a B-tree; it is a sequential scan.
  There is no stemming, no ranking, no typo tolerance. At 5M products that is seconds per query.
* **Exact counting at scale.** Counting distinct users per page per day exactly needs memory proportional to
  distinct users. A HyperLogLog sketch answers within about 1% in 12 KB regardless of cardinality.
* **Unbounded recomputation.** A nightly job that recomputes everything from scratch takes 6 hours today and
  will take 12 next year; when it fails at hour 5 there is no way to resume. Idempotent, partitioned,
  re-runnable jobs are what make a pipeline operable.

The staff-level skill is not knowing that ClickHouse is fast. It is knowing that it is fast because it
reads sorted, compressed column chunks sequentially and skips granules using a sparse index, and therefore
knowing exactly which queries (point lookups, frequent single-row updates) it is terrible at, and what you
must do about duplicates, late data and small inserts.

## 2. Mental model: the data plane has three layers

```mermaid
flowchart LR
  subgraph Sources
    A[OLTP DB] -->|CDC / WAL| K
    B[Apps: events] --> K
    U[Uploads] --> O
  end
  K[(Log: Kafka-style)] --> S[Stream processor]
  K --> L[Batch landing: files in object store]
  O[(Object store)] --> L
  L --> B2[Batch jobs / DAG]
  S --> OLAP[(OLAP store)]
  B2 --> OLAP
  K --> IDX[(Search index)]
  OLAP --> D[Dashboards]
  IDX --> Q[Search API]
  O --> CDN[CDN]
```

1. **System of record**: OLTP database(s) and object storage for blobs. Correctness lives here.
2. **Transport and transformation**: a log (module 08's territory), stream processors, and batch jobs. Their
   job is to derive other representations of the same facts.
3. **Serving stores**: OLAP engine, search index, time-series DB, cache, CDN. Each is a *derived,
   rebuildable* view optimized for one access pattern.

The rule that keeps this sane: **every serving store must be rebuildable from the system of record or the log.**
If you cannot drop the Elasticsearch cluster and rebuild it from source in a bounded time, it is secretly a
system of record, and you have taken on a durability obligation it was not designed for. Elasticsearch in
particular is not designed to be the only copy of your data.

The second mental model is the access-pattern table. Pick the store from the pattern, not the brand:

| Access pattern | Shape | Right structure | Wrong structure |
|---|---|---|---|
| Fetch blob by key, whole | GET key | Object store, CDN in front | Row store |
| Point lookup by PK | 1 row | B-tree / LSM KV | Columnar |
| Scan 3 of 40 columns over billions of rows | aggregate | Columnar | Row store |
| Match words, rank by relevance | text query | Inverted index | `LIKE` |
| Nearest neighbors of an embedding | vector | ANN graph (HNSW) | Exact scan beyond ~1M vectors |
| Points within radius | geo | Geohash / S2 / H3 / R-tree | Two range predicates on lat, lon |
| "Seen before?" | membership | Bloom filter | Giant hash set |
| "How many distinct?" | cardinality | HyperLogLog | `COUNT(DISTINCT)` on everything |

## 3. Block, file and object storage

| | Block | File (POSIX / NFS) | Object |
|---|---|---|---|
| Unit | Fixed-size blocks, addressed by LBA | Files in a hierarchy | Immutable blob + metadata under a flat key |
| Interface | SCSI/NVMe, mounted as a disk | open/read/write/seek/rename | HTTP: PUT, GET (with Range), DELETE, LIST |
| Mutation | In-place, byte granularity | In-place, append, rename | Replace whole object only (no partial update) |
| Latency | 0.1-1 ms (cloud SSD volumes, approx) | 1-10 ms | 10-100 ms first byte (approx) |
| Scale | TBs per volume, one attached host | TBs-PBs, metadata server is the limit | Effectively unbounded objects and bytes |
| Used for | Database data directories, boot disks | Shared home dirs, legacy apps | Media, backups, data lake, logs, model artifacts |
| Cost per GB-month (approx, relative) | highest | middle | lowest, plus per-request and egress fees |

Databases want block storage because they need in-place updates and `fsync` semantics. Object stores cannot
offer those: no append, no rename, no partial overwrite. This is precisely why lakehouse table formats exist
(Section 6): they build transactions out of immutable files plus an atomically-updated pointer.

### 3.1 S3 semantics you must know exactly

* **Namespace is flat.** `a/b/c.jpg` is one key; "folders" are a UI convention over key prefixes with `LIST`
  using `prefix` and `delimiter`.
* **Consistency.** Since December 2020 Amazon S3 provides strong read-after-write consistency for PUT of new
  objects, overwrites, deletes, and LIST. Before that, overwrites and deletes were eventually consistent and
  LIST could lag. Other S3-compatible stores differ: MinIO is strongly consistent for single-site deployments;
  check the vendor's guarantees rather than assuming.
* **Atomicity.** A PUT is all-or-nothing for one key. There are no multi-key transactions, and no atomic
  rename: a "rename" is COPY then DELETE, cost proportional to size. Never design a commit protocol on rename
  on object storage (the classic Hadoop `FileOutputCommitter` rename-based commit was slow and non-atomic on
  S3, which is why S3A committers and table formats exist).
* **Limits (S3).** Single PUT up to 5 GB; objects up to 5 TiB via multipart; multipart parts 5 MiB to 5 GiB
  (the last part may be smaller than 5 MiB), at most 10,000 parts per upload. Therefore a 5 TiB object needs
  parts of at least roughly 525 MiB. Request rates scale per prefix (documented as at least 3,500 writes and
  5,500 reads per second per prefix); do not rely on exotic key-prefix randomization any more, but do avoid
  funneling all traffic at one hot key.
* **Cost model.** Roughly: storage per GB-month (Standard around $0.02-0.03), requests per 1,000 (PUT/LIST about
  10x the price of GET), egress to the internet per GB (about $0.05-0.09, which often dominates). All
  approximate; always recompute from the current price list. Consequence: a billion tiny objects costs far more
  in request fees and metadata than the same bytes in 10,000 large ones.

### 3.2 Multipart upload and resumability

Multipart is the primitive behind big-file upload: `CreateMultipartUpload` returns an `UploadId`; each
`UploadPart` (numbered 1..N) returns an `ETag`; `CompleteMultipartUpload` with the ordered `(part number,
ETag)` list makes the object appear atomically. Parts upload in parallel, retry individually, and can be
resumed days later by listing uploaded parts (`ListParts`). Incomplete uploads **still cost storage** and
are invisible in normal listings: add a lifecycle rule to abort incomplete multipart uploads after, say, 7 days.

Design a resumable upload service around three states, regardless of provider:

```mermaid
sequenceDiagram
  participant C as Client
  participant API as Upload API
  participant S as Object store
  C->>API: POST /uploads {size, sha256, content_type}
  API->>S: CreateMultipartUpload
  API-->>C: {upload_id, part_size, presigned URL per part}
  par parallel parts
    C->>S: PUT part k (presigned)
    S-->>C: ETag_k
  end
  C->>API: POST /uploads/{id}/complete {parts:[(k,ETag_k)]}
  API->>S: CompleteMultipartUpload
  API->>API: verify size/checksum, enqueue processing
  API-->>C: 201 {object_key}
```

The bytes never pass through your API servers. That single decision removes the most common failure of
naive upload designs: application servers holding gigabytes in memory or on disk, tying up worker threads for
minutes per request, and being killed by load balancer idle timeouts.

**Presigned URLs.** A presigned URL embeds the method, bucket/key, expiry and a signature computed (AWS SigV4)
from the caller's secret key over those fields. Anyone holding the URL can perform exactly that operation until
expiry; the maximum validity for SigV4 presigned URLs is 7 days. Properties: it is a bearer credential (treat
as a secret, short expiry such as 5-15 minutes for uploads), it can pin headers such as `Content-Type`, and
it cannot by itself enforce a size limit on a plain PUT (use a presigned POST policy with
`content-length-range`, or verify after the fact and delete). The signature binds the *key*: your API chooses
the key (never trust a client-supplied path, to prevent overwriting other users' objects).

**Chunking choice.** Part size trades per-request overhead against retry cost. With 100 Mbit/s uplink
(12.5 MB/s), a 64 MiB part takes about 5 s; a failure wastes at most that. A 5 MiB part is 0.4 s but a 100 GiB
file then needs 20,480 parts, which exceeds the 10,000 cap. Rule: `part_size = max(min_part, ceil(size/10000))`,
typically 8-64 MiB.

**Download.** Serve large downloads with HTTP `Range` requests and a CDN in front; for resumable download
the client sends `Range: bytes=N-` plus `If-Range: <etag>` so that a changed object restarts rather than
splices two versions.

### 3.3 Durability: replication versus erasure coding

"Eleven nines" (99.999999999%) is S3's *design* durability for Standard; it is a statement about loss of
objects, not about availability (Standard availability is designed for 99.99%). How do you reach such numbers?

**Replication, factor 3.** Storage overhead 3.0x (200% extra). Assume independent disk annual failure rate
`lambda = 2%` and a repair window `w = 1 day`, so the probability that a specific other disk dies inside the
window is `p = 0.02/365 ~ 5.5e-5`. A group loses data if, after the first failure, both other copies fail before
repair: `3 * lambda * p^2 ~ 3 * 0.02 * 3.0e-9 ~ 1.8e-10` per group per year (approximate; independence is
a strong assumption).

**Reed-Solomon erasure coding RS(k, m).** Split the object into `k` data fragments, compute `m` parity
fragments, store all `n = k + m` on distinct failure domains. Any `k` fragments reconstruct the object, so
it tolerates `m` losses. Overhead is `n/k`. For RS(10,4): overhead 1.4x, tolerates 4 losses. Loss requires
4 more failures among the other 13 in the window: `n * lambda * C(13,4) * p^4 ~ 14 * 0.02 * 715 * 9.0e-18
~ 1.8e-15` per group per year. So RS(10,4) is *both* cheaper (1.4x vs 3x) and about 10^5 times safer on paper.

| | 3x replication | RS(10,4) |
|---|---|---|
| Storage overhead | 3.0x | 1.4x |
| Tolerated simultaneous losses | 2 | 4 |
| Read (healthy) | 1 fragment, 1 node | k fragments from k nodes (or read data fragments only) |
| Degraded read | Any surviving copy | Fetch k fragments, decode: CPU plus network amplification |
| Repair traffic per lost fragment | 1x object size | k x fragment size = about 1x object size read, spread over 10 nodes |
| Small-object write | 3 writes | n writes, small fragments: inefficient below ~1 MB |
| Where used | Hot data, small objects, metadata, low-latency | Warm/cold bulk data, large objects |

Counter-example to the tidy story: the math assumes independent failures. Correlated failures (shared rack
power, firmware bugs, one drive batch, operator error) dominate in practice, so fragments go to different racks
and zones, and versioning plus cross-region replication exist to guard against *mistaken deletion*, which no
erasure code does. Azure's Local Reconstruction Codes (Huang et al., 2012) and Facebook's f4 (Muralidhar et al.,
OSDI 2014: RS(10,4) in a datacenter plus XOR across datacenters) trade a little overhead for cheaper repair.

### 3.4 Lifecycle tiers

Storage classes trade storage price against retrieval price, minimum storage duration (30-180 days for
archive tiers, provider specific) and first-byte latency (milliseconds to hours). Tier by *measured* access
age, never by hope; compact tiny objects first, because a transition is a per-object request charge; and
always expire noncurrent versions and incomplete multipart uploads.

### 3.5 Failure modes: object storage

Three to know cold. **503 SlowDown**: request rate on one prefix beyond partition capacity; retry with
exponential backoff and jitter, spread keys. **Half-written dataset visible**: a writer touching many keys is not
atomic; write to a staging prefix and publish via an atomic manifest or pointer swap. **Silent corruption**:
the multipart ETag is not a content hash; store and verify a SHA-256 end to end. Section 15 has the rest.

## 4. File formats and layout

### 4.1 Row versus columnar

A row store lays out all fields of row 1, then row 2, and so on. A column store lays out all values of column
A, then all of column B. Consider `events(ts, user_id, session_id, event_type, page, device, country,
latency_ms)` with 100M rows of roughly 100 bytes each, about 10 GB raw. Query: average `latency_ms` by
`country` for the last hour.

| | Row store | Column store |
|---|---|---|
| Bytes read | All 10 GB of qualifying pages (or an index, then random heap reads) | Only `ts`, `country`, `latency_ms`: 3 columns, roughly 1.5 GB raw before compression |
| Compression | 2-3x (mixed types per page) | 5-20x (same type, low entropy, sorted runs) |
| After compression | ~4 GB | ~100-300 MB for these columns (approximate) |
| Point lookup / single-row update | Excellent | Poor: touches every column file |
| Insert one row | Cheap | Expensive per row; batch required |

Why columns compress so well: dictionary encoding (low-cardinality `country` becomes 8-bit codes), run-length
encoding on sorted columns, delta encoding for timestamps (consecutive deltas are tiny), bit-packing, then a
general-purpose codec on top. Foundational reading: C-Store (Stonebraker et al., 2005), "Column-Stores vs.
Row-Stores" (Abadi, Madden, Hachem, SIGMOD 2008), and for nested data, Dremel (Melnik et al., 2010), whose
repetition/definition levels Parquet adopted.

### 4.2 Parquet and ORC, conceptually

A Parquet file is a sequence of **row groups** (typically 128 MB to 1 GB of data; each is the unit of
parallelism), each containing one **column chunk** per column, each split into **pages** (about 1 MB; the unit of
encoding and compression). A **footer** at the end holds the schema and per-column-chunk statistics (min, max,
null count, optionally Bloom filters). A reader reads the footer first (one range GET at the end of the
file), then uses statistics to *skip row groups* whose min/max cannot satisfy the predicate (**predicate
pushdown**) and range-reads only needed columns (**projection pushdown**). ORC is the same idea with
different names: **stripes** instead of row groups, with indexes and statistics per stripe and per ~10,000 rows.

Practical consequences you can measure in Lab 2:

* Min/max skipping only works if data is *sorted or clustered* by the filter column. If `ts` is random across
  row groups, every group's range is the full range and nothing is skipped. Sort within a file, and partition
  across files, by what you filter on.
* Small files are the number one lakehouse performance problem: each file costs an open, a footer read and a
  request. Target 128 MB-1 GB files; compact periodically.
* Compression codecs (approximate relative ordering): Snappy and LZ4 are fastest with ratio about 2x; ZSTD gives
  better ratios (3-5x on such data) at moderate CPU and is a good default; gzip is slow for little gain over zstd.

### 4.3 Partition layouts

Directory partitioning (`events/dt=2026-03-01/country=DE/part-0007.parquet`, "Hive-style") lets the planner
prune whole directories by predicate. Rules: partition on columns that appear in nearly every filter and have
bounded cardinality (date, region), never on high-cardinality keys (user_id gives millions of directories
holding tiny files). A useful sanity check: partitions x files-per-partition should land in the thousands, not
millions, and each file should exceed 100 MB. Partition by *event date* for time-sliced queries, but note that
reprocessing late data now rewrites old partitions; this is the origin of the backfill problem in Section 9.

## 5. OLAP engines: why a columnar engine is fast

"OLAP engine" means: read-mostly, scan-and-aggregate over many rows with few columns, seconds-to-subsecond
latency, high concurrency of modest queries (dashboards). Examples: ClickHouse, Druid, Pinot (real-time
serving), and BigQuery/Snowflake/Redshift (warehouses). The mechanisms are generic; ClickHouse is the lab
vehicle.

**Vectorized execution.** Interpreting an expression tree one row at a time incurs a virtual call and branch
per row per operator (tens of nanoseconds). Vectorized engines pass **blocks** of about 1,000-65,000 values
per column through each operator in a tight loop that the CPU can pipeline and auto-vectorize (SIMD). The
idea was popularized by MonetDB/X100 (Boncz, Zukowski, Nes, CIDR 2005). Typical result (approximate,
hardware dependent): a single core aggregates on the order of 0.5-2 GB/s of uncompressed column data, and
engines scale near-linearly across cores, so a 16-core laptop scans 100M rows x 3 narrow columns in well under
a second once data is in the OS cache.

**MergeTree: the idea.** ClickHouse's core table engine is an LSM-flavored, immutable-parts design:

1. Each `INSERT` writes a new **part**: a directory with one compressed file per column, data **sorted by the
   table's `ORDER BY` key**.
2. A **sparse primary index** stores one entry per **granule** (default 8,192 rows), not per row. 100M rows
   is about 12,200 index entries, so the index fits in memory at a few hundred KB. A filter on a prefix of the
   sort key binary-searches the index and reads only matching granules.
3. Background **merges** combine small parts into larger sorted parts, keeping the part count bounded. If
   inserts outrun merges, ClickHouse throttles and eventually rejects inserts with a "too many parts" error.
4. `PARTITION BY` (usually month or day) groups parts so that dropping or moving an old partition is a metadata
   operation, which is also how you implement retention.

Consequences. (a) **Insert in batches** of tens of thousands to a million rows; one-row inserts create one part
each and will overload merges (use client-side batching or the async insert feature). (b) **`ORDER BY` is the most
important design decision**: put low-cardinality columns you always filter on first, then the time column,
for example `(event_type, toStartOfHour(ts), user_id)` for the workload in Lab 2. (c) Updates and deletes are
heavy asynchronous "mutations" that rewrite parts; model corrections as new rows (`ReplacingMergeTree` or
`CollapsingMergeTree` collapse them *eventually, at merge time*, so queries needing exact dedup use `FINAL` or
aggregate defensively). (d) A single-row primary-key lookup reads one whole granule (8,192 rows x needed columns),
which is fine, but you will not get Postgres-class point-lookup rates under concurrent load.

**Pre-aggregation.** The cheapest query is the one you already answered. Materialized views that maintain
rollups (for example, per-minute counts by page and country) trade storage and ingest cost for 100-1,000x
faster dashboards, at the price of fixed dimensions. A good pattern: raw table for ad-hoc, rollup table for
dashboards, with `AggregatingMergeTree` storing HLL or quantile *states* that merge correctly.

**Postgres versus columnar.** Partitioned, well-indexed Postgres with parallel query handles 10-100M analytical
rows in seconds. Move to a columnar engine when `EXPLAIN (ANALYZE, BUFFERS)` shows the scan itself is the
cost (roughly beyond 500M-1B rows, or when heavy scans must not hurt OLTP), and measure first (Lab 2).

## 6. Data lake, warehouse, lakehouse

| | Warehouse | Data lake | Lakehouse |
|---|---|---|---|
| Storage | Proprietary managed columnar storage | Open files (Parquet/ORC/JSON/CSV) in object storage | Open files plus a transaction log/metadata layer |
| Schema | Schema-on-write, enforced | Schema-on-read, often unenforced | Enforced and evolvable via table metadata |
| Transactions | Yes | No (just files) | Yes (ACID per table, via the metadata layer) |
| Engines | One (the warehouse's) | Many (Spark, Trino, Presto, Hive, DuckDB) | Many, over the same table |
| Failure mode | Cost, lock-in | "Data swamp": no schema, no lineage, no deletes | Small files, metadata growth, compaction ops |
| Choose when | BI-centric, SQL-first team, want managed | Cheap raw retention, ML, many engines | Both, and you need updates/deletes/GDPR erasure on lake data |

**How a lakehouse gets ACID from an object store.** The table is a directory of immutable Parquet files plus a
metadata log. Delta Lake keeps an ordered `_delta_log/` of JSON commit files (with periodic checkpoints);
Iceberg keeps a tree of metadata files, manifest lists, and manifests pointing at data files, swapped by an
atomic pointer update in a catalog; Hudi keeps a timeline. A commit writes new data files, then atomically
publishes a new table version (a put-if-absent of the next log entry, or a catalog compare-and-swap).
Readers pin a version, so they get snapshot isolation and **time travel**; concurrent writers are serialized by
optimistic concurrency, so one retries on conflict. Updates and deletes rewrite affected files (copy-on-write)
or write delete files merged at read time (merge-on-read). Reference: "Delta Lake: High-Performance ACID Table
Storage over Cloud Object Stores" (Armbrust et al., VLDB 2020) and "Lakehouse: A New Generation of Open
Platforms..." (Armbrust et al., CIDR 2021).

## 7. Search

### 7.1 The inverted index

A **forward index** maps document to terms; an **inverted index** maps term to the list of documents
containing it. For each term the dictionary stores a **postings list**: sorted doc IDs, usually with term
frequency and optionally positions (needed for phrase queries and proximity).

```
docs:  0:"red running shoes"   1:"blue running shorts"   2:"red wine glass"
index: red     -> [0, 2]
       running -> [0, 1]
       shoes   -> [0]        shorts -> [1]
       blue -> [1]  wine -> [2]  glass -> [2]
```

Query `red AND running` intersects sorted lists `[0,2] AND [0,1] = [0]` in `O(|a| + |b|)`, or faster using
**skip lists** (jump ahead in the longer list) and compressed integer encodings: postings are stored as
*gaps* (deltas) which are small and compress with frame-of-reference/bit-packing (Lucene uses blocks of 128
doc IDs) or Roaring bitmaps for filters. The term dictionary is typically an FST (finite state transducer) in
Lucene, which is compact and supports prefix and fuzzy automaton intersection.

**Analysis chain.** Text becomes terms through: character filters, a **tokenizer** (split on Unicode word
boundaries; for CJK, dictionary or n-gram tokenizers), then token filters: lowercase, stop words, **stemming**
(`running` to `run`), synonyms, ASCII folding. The *same* chain (or a deliberately different one, for
autocomplete) must be applied at index and query time; mismatches are the number one cause of "my document
is there but not found". Language matters: a wrong stemmer silently lowers recall.

### 7.2 Scoring: TF-IDF and BM25

Intuition: a term is a better evidence of relevance if it appears often in the document (**TF**), is rare in the
corpus (**IDF**), and the document is not just long (**length normalization**). Classic TF-IDF multiplies raw
`tf` by `log(N/df)`; it lets a document repeating a word 50 times dominate linearly. **BM25** (Robertson et
al.; see Robertson and Zaragoza, "The Probabilistic Relevance Framework: BM25 and Beyond", 2009) saturates
term frequency:

```
score(q, d) = sum over terms t in q of
    IDF(t) * tf(t,d) * (k1 + 1) / ( tf(t,d) + k1 * (1 - b + b * |d| / avgdl) )

Lucene IDF(t) = ln( 1 + (N - df + 0.5) / (df + 0.5) )      defaults: k1 = 1.2, b = 0.75
```

`k1` controls saturation: as `tf` grows the term contribution approaches `IDF * (k1 + 1)`, so a 50x repeat
is worth only a little more than a 5x repeat. `b` in [0,1] controls length normalization (0: none; 1: full).
Worked example: `N = 1,000,000`, a term with `df = 1,000` has IDF = ln(1 + 999,000.5/1,000.5) ~ 6.9; a term with
`df = 500,000` has IDF ~ 0.69. Ten times fewer matching documents is a ten-times-stronger signal. Elasticsearch
and Lucene use BM25 as the default similarity (since Lucene 6 / Elasticsearch 5). Section 12.4 implements it.

Product search counter-example: BM25 over `title` is a *baseline*. E-commerce ranking blends text relevance with
popularity, margin, stock, recency and personalization. Use per-field boosts (`title^3`, `brand^2`,
`description`), lower `b` for short fields (titles barely vary in length, so strong normalization adds
noise), and evaluate changes offline on a labeled set (nDCG@10, MRR), not by anecdote.

### 7.3 Elasticsearch-like architecture

* An **index** is split into a fixed number of **primary shards**; each shard is a self-contained Lucene index
  with **replica** copies elsewhere. A document goes to shard `hash(routing_key) mod num_primary_shards`
  (routing key defaults to `_id`). That formula is why the primary shard count cannot be changed in place
  (the split/shrink APIs create a new index): it is the same "mod N" resharding problem from module 05.
* A query is **scatter-gather**: the coordinating node sends it to one copy of every shard, each shard returns its
  local top `from+size` (id and score), the coordinator merges, then fetches the winning documents (query
  then fetch). Latency is the *slowest* shard (tail latency amplification, module 02), and deep pagination
  costs `shards x (from+size)`; that is why `index.max_result_window` defaults to 10,000 and `search_after`
  exists.
* **Segments and near-real-time (NRT).** A shard writes to an in-memory buffer; **refresh** (default every 1
  second if the index is being searched) writes the buffer as a new immutable **segment** that becomes
  searchable *without fsync*. Durability comes from the **translog** (write-ahead log, fsynced per request by
  default); a **flush** commits segments to disk and truncates the translog. Segments are never modified;
  deletes mark a bit in a per-segment deleted-docs bitmap, updates are delete plus re-insert, and background
  **merges** combine segments and finally drop deleted docs. So a document is searchable about 1 second after
  indexing, not immediately, and a bulk load should set `refresh_interval: -1`, then restore it.
* **Shard sizing** (approximate guidance): shards of 10-50 GB; keep the count of shards per node in the low
  hundreds at most, since each shard has fixed memory and cluster-state overhead. Over-sharding (1,000
  tiny shards) is the most common self-inflicted wound; so is the other extreme, one 500 GB shard that takes
  hours to recover. JVM heap: no more than about 50% of RAM and below ~31 GB so compressed object pointers
  stay on; leave the rest to the OS page cache, which is where Lucene's speed comes from.
* **Replication.** Writes go to the primary, which forwards to in-sync replicas. Replicas add read capacity
  and survive node loss; they do not make Elasticsearch a safe primary store, and cluster-wide failures
  (bad mapping, accidental delete-by-query) apply to all copies.

### 7.4 Relevance versus recall, typeahead, and geo

* **Precision and recall.** Requiring all terms (AND) gives precision and risks zero results; OR gives recall and
  junk. Production pattern: `minimum_should_match` (for example 75%), plus fallbacks (relaxed query, spell
  correction via edit distance up to 2 using automata, synonyms) when results are few. Measure *zero-result
  rate* as a first-class metric.
* **Typeahead options.** (1) A **trie** of popular queries with top-K completions precomputed per node: lookup is
  `O(prefix length)`; memory is the cost (compress as a radix tree or FST). (2) **Edge n-grams** at index time
  (`shoes` becomes `s, sh, sho, shoe, shoes`): ordinary inverted-index lookups, but 5-10x larger on that
  field. (3) A **completion suggester** (in-memory FST with weights). Feed it from query logs (popularity),
  not just the catalog; budget p99 under about 50-100 ms since it fires per keystroke; debounce on the client and
  cache prefixes of length 1-3 (hot and Zipf-distributed).
* **Geo search.** Index point locations so that "within 2 km" is a few cell lookups. See Section 11.

### 7.5 Vector search and ANN basics

Embedding models map text or images to vectors (typically 128-1,536 floats); similarity is cosine or inner
product. **Exact** nearest neighbor is a scan: 10M vectors x 768 dims x 4 B = about 30 GB read per query,
seconds of memory bandwidth per query. **Approximate** nearest neighbor (ANN) trades recall for
speed:

* **HNSW** (Malkov and Yashunin, 2016/2018): a layered proximity graph. Upper layers are sparse "express lanes"
  (a skip-list analogy); a query enters at the top layer, greedily walks to the neighbor closest to the
  query, drops a layer, and at layer 0 runs a best-first search with a candidate list of size `ef_search`.
  Build parameters: `M` (links per node; memory about `M * 2 * 4` bytes of graph per vector on top of the
  vector itself) and `ef_construction`. Query-time `ef_search` is the recall/latency dial: higher means more
  recall, slower. Complexity is about logarithmic in `N` in practice. Costs: the whole graph should be in RAM,
  inserts are slow-ish, deletes are awkward (tombstones), and filtered search ("in category X") can
  hurt recall because the graph walk wanders through filtered-out nodes.
* **IVF** (k-means clusters, probe the `nprobe` nearest) and **product quantization** (8-64 bytes per vector,
  10-100x memory savings, some recall loss) are the other families: IVF-PQ is memory frugal, HNSW faster at high recall.
* Always report **recall@k against exact ground truth** next to latency; an ANN latency number without a
  recall number is meaningless. Lucene (hence Elasticsearch and OpenSearch) ships HNSW; Postgres has the
  `pgvector` extension.

## 8. Time-series databases

Workload: enormous append-only writes (hosts x metrics x every 10 s), queries over recent windows plus
rollups, data ages out. Ten thousand hosts x 100 metrics at 10 s intervals is 100,000 samples/s, 8.6 billion
per day.

* **Ingest.** Samples buffer in memory (plus a WAL), then flush as immutable time-ordered blocks. Compression
  is dramatic because adjacent samples are similar: Facebook's Gorilla paper (Pelkonen et al., VLDB 2015)
  stores timestamps as delta-of-delta (regular intervals encode to 1 bit) and values as XOR of consecutive
  floats, averaging about 1.37 bytes per 16-byte (timestamp, double) point. Prometheus's TSDB uses an
  adaptation of this.
* **Downsampling and retention.** Keep raw at full resolution for days, 1-minute rollups for weeks, 1-hour
  for years: storage falls by `interval ratio` per tier. Rollups must store mergeable aggregates (sum, count,
  min, max; histograms or sketches for percentiles), never an average of averages. Retention is by dropping whole
  time blocks, which is cheap; this is why time partitioning matters.
* **Cardinality is the killer.** The number of active series is the product of distinct values of every label.
  `http_requests{host, route, status}` with 1,000 x 50 x 8 is 400,000 series. Adding `user_id` (10M
  values) as a label makes it 4 trillion potential series; the index (series ID to postings of labels) outgrows memory
  and ingest collapses. Symptoms: head-block memory growth, slow queries, OOM on restart while replaying the
  WAL. Rule: labels are for dimensions with bounded, small cardinality; put unbounded identifiers in logs,
  traces, or an OLAP store. Budget roughly 1-3 KB of memory per active series (approximate, system dependent).
* **Out-of-order and late samples** are rejected or handled specially by many engines; know your engine's window.

## 9. Batch processing

### 9.1 MapReduce, the idea that outlived the framework

MapReduce (Dean and Ghemawat, OSDI 2004): `map(record) -> (key, value)*`; the framework **shuffles** by key
(partition, sort, transfer over the network); `reduce(key, values) -> output`. Fault tolerance comes from
**deterministic, side-effect-free tasks over immutable inputs**: a failed task is simply rerun elsewhere. The
shuffle is the expensive step (network and disk), which is why modern engines (Spark, Trino, Flink batch)
optimize it with map-side combining (partial aggregation before the shuffle), broadcast joins (ship the small
table to everyone, avoid shuffling the big one) and skew handling. **Skew** is the standard failure: one key
(a celebrity user, `country='US'`, NULL) gets 40% of the data, one reducer runs for hours while 999 idle.
Mitigations: salt the hot key (`key#0..key#9`) then re-aggregate, broadcast the small side, or pre-aggregate.

### 9.2 DAG schedulers and the properties of a good job

Pipelines are DAGs of tasks with dependencies (Airflow, Dagster, Argo, and cron plus make for small ones). A
scheduler gives retries, backfill, dependency tracking and visibility; it does **not** make jobs correct. Rules:

1. **Idempotent.** Running a task twice for the same input interval leaves the same final state. Implement
   by *overwriting a deterministic output location* (write to a staging path, then atomically publish; or
   `INSERT OVERWRITE PARTITION`; or delete-then-insert in one transaction), never by blind appends.
2. **Parameterized by the logical (data) interval**, not the wall clock. `run(date=2026-03-01)` produces
   the same result whether it runs at 02:00 that night or six months later. Code that calls `now()` inside a
   task is a bug.
3. **Partitioned inputs and outputs** so a backfill of one day touches one partition.
4. **Atomic publish.** Consumers must never see half of a day.
5. **Data-dependent triggers** (a sensor on "partition landed" or a watermark/manifest) rather than "02:00
   should be enough".

**Backfill** means rerunning history (a bug fix, a new column, late data). Design for it on day one: a
bounded-parallelism rerun of N daily partitions, output isolated until validated, then swapped in. **Late data**
is why daily batch is only "eventually right": yesterday's events arrive today. Options: reprocess a trailing
window (the last 3 days, every night), keep partitions open for a lateness period then seal, or route late events
to a correction path (Section 10).

## 10. Stream processing

### 10.1 Event time, processing time, windows, watermarks

**Event time** is when the thing happened (phone clock); **processing time** is when the system saw it. They
differ by network, offline phones, retries and queue backlog: seconds typically, hours or days for mobile. A
count "per minute" is only well defined in event time; computing it by processing time makes results depend on
backlog (a consumer catching up after an outage reports a huge spike in the wrong minute). The framework is
from "The Dataflow Model" (Akidau et al., VLDB 2015) and its book-length treatment "Streaming Systems"
(Akidau, Chernyak, Lax, 2018).

Window types: **tumbling** (fixed, non-overlapping; each event in exactly one), **sliding/hopping** (size S,
slide D; each event is in `S/D` windows, so cost multiplies), **session** (gap-based per key; merges when
events bridge two sessions).

A **watermark** is the system's estimate that no more events with event time below `W` will arrive. When `W`
passes a window's end, the window can be finalized. A common heuristic: `W = max_event_time_seen - allowed_lateness`.
It is a trade-off dial, not a fact: a small bound gives low latency and more late drops; a large bound gives
completeness and delays every result by that bound. Handling events that arrive behind the watermark is a
policy choice: drop (and count them), emit a **correction** (update the already-emitted window, requiring the
sink to support upserts), or send to a side output for batch repair. Section 12.5 implements this.

```mermaid
flowchart LR
  E[events, arrive out of order] --> W{event_time >= watermark?}
  W -- yes --> A[add to open window state]
  W -- no --> L[late: side output / correction]
  A --> F{watermark passes window end?}
  F -- yes --> EM[emit result, drop state]
  F -- no --> A
```

### 10.2 State, checkpoints and exactly-once

Stateful operators (a window count, a join buffer) keep **keyed state** partitioned like the input. To
survive failure, the engine periodically takes a consistent snapshot of all operator state plus input
offsets (Flink uses asynchronous barrier snapshots, a variant of Chandy-Lamport; Kafka Streams uses changelog
topics). On recovery it restores state and **rewinds the input to the snapshot offsets**, reprocessing events.
So the engine gives *at-least-once* processing internally and *exactly-once state effects*. End-to-end
exactly-once additionally needs the **sink** to cooperate, via one of:

| Sink strategy | How | Cost / limits |
|---|---|---|
| Idempotent writes | Deterministic key, e.g. `(window_start, page)` primary key, `UPSERT` | Simplest and most robust; requires natural keys |
| Transactional two-phase | Pre-commit output with the checkpoint, commit when the checkpoint completes (Kafka transactions; Flink two-phase-commit sinks) | Latency = checkpoint interval; sink must support transactions |
| Dedup at consumer | Unique event ID, dedup table or Bloom filter plus exact check | State and memory; window of dedup bounded |

"Exactly-once" is therefore a property of *effects*, achieved by at-least-once delivery plus idempotence
or atomic commit. If someone claims exactly-once delivery over an unreliable network, ask what happens when
the ack is lost.

### 10.3 Lambda versus kappa

**Lambda** (Marz): a batch layer recomputes accurate views from the master dataset; a speed layer provides
low-latency approximations; queries merge both. Strength: batch is simple and correct, stream mistakes are
bounded to the not-yet-batched window. Cost: two codebases computing the same logic, which drift (the
standing complaint). **Kappa** (Kreps, "Questioning the Lambda Architecture", 2014): one stream-processing
codebase; reprocessing means replaying the retained log through a new version of the job into a new output
table, then switching over. Strength: one code path. Cost: requires long log retention (or tiered storage),
a stream engine strong enough for backfill throughput, and discipline about event time. Modern pragmatic
answer: stream for freshness, a scheduled batch reconciliation as a *check*, which is exactly the project's
requirement. If hourly stream totals and daily batch totals disagree beyond a tolerance, you have found a bug
(a dedup gap, a lateness bound too small, a timezone mismatch) before a customer did.

### 10.4 CDC and data pipelines

**Change data capture** reads the database's replication log instead of polling tables: in Postgres, *logical
decoding* via a replication slot (with the `pgoutput` or `wal2json` plugins); Debezium is the best-known
connector, turning row changes into events on a log. Advantages: captures deletes and every intermediate
version, low load, ordered per row, no `updated_at` bugs. Hazards:

* **A stalled consumer pins WAL.** An inactive replication slot makes Postgres retain WAL indefinitely until
  the disk fills and the *primary* goes down. Alert on `pg_replication_slots` retained bytes
  (`restart_lsn` lag) and set `max_slot_wal_keep_size`.
* **Initial snapshot plus streaming** must be stitched without gaps or duplicates (record the LSN, snapshot,
  then stream from that LSN).
* **Schema changes** break downstream consumers; use a schema registry and compatible evolution.
* Delivery is at-least-once, so sinks must be idempotent and apply events in log order by primary key.
* The **transactional outbox** pattern (write the event to an `outbox` table in the same transaction, CDC the
  outbox) avoids dual-write inconsistency; module 08 covers it.

### 10.5 Data quality

Pipelines rot silently, so put checks at boundaries, as code, with alerts: **schema** (quarantine, never silently
coerce); **volume and freshness** (row count within 3 sigma of the same weekday, max event time under N minutes
old; a job that succeeds with zero rows is the commonest silent failure); **uniqueness and referential
integrity** (duplicate `event_id` rate, orphans); **distribution** (null rate, cardinality drift); and above
all **reconciliation**: two independent computations of one number agree (batch versus stream, source versus
warehouse via row counts and `sdm util checksum`). It catches errors no other check can name. Route bad
records to a dead-letter path with a metric so they are inspectable and replayable.

## 11. Deduplication, probabilistic structures and geospatial indexing

### 11.1 Content-addressed storage

Name a blob by `sha256(bytes)`: identical content gets the same key, giving free **deduplication**, immutability,
trivial integrity checks and perfect cacheability (Git, Docker layers, restic and borg work this way). Fixed-size
chunks break dedup when a byte is inserted (every later boundary shifts), so **content-defined chunking**
cuts where a rolling hash satisfies `hash mod 2^13 == 0` (about 8 KiB average chunks) and keeps boundaries
stable. Costs: a chunk index (about 48 B per chunk; 1 PB of 8 KiB chunks is about 1.2e11 chunks, roughly 6 TB
of index, hence larger chunks and sampled indexes at scale), garbage collection by reference counting or
mark-and-sweep, and privacy leakage (a cross-user dedup probe reveals whether someone stored a file).

### 11.2 Probabilistic data structures

| Structure | Question | Error | Memory | Mergeable | Delete |
|---|---|---|---|---|---|
| Bloom filter (Bloom 1970) | Is x in the set? | False positives only; never false negatives | `-n ln p / (ln 2)^2` bits: 9.6 bits/key at 1%, 14.4 at 0.1% | Yes (bitwise OR, same size and hashes) | No (counting variant costs 4x) |
| Cuckoo filter (Fan et al. 2014) | Same | False positives only | Often lower than Bloom below ~3% FPR | Not simply | Yes |
| HyperLogLog (Flajolet et al. 2007; HLL++ Heule et al. 2013) | How many distinct? | Std error `1.04/sqrt(m)` | `m` registers of 6 bits; `m = 2^14` gives 0.81% in about 12 KB | Yes (register-wise max) | No |
| Count-min sketch (Cormode and Muthukrishnan 2005) | How often did x occur? | Overestimates by up to `eps * N` w.p. `1 - delta` | `ceil(e/eps) * ceil(ln(1/delta))` counters | Yes (add tables) | Decrement only for strict turnstile |
| Top-K / heavy hitters | Most frequent items | Count-min plus a small heap, or Space-Saving | small | Approximately | n/a |

**Bloom filter mechanics.** `m` bits, `k` hash functions. Insert sets `k` bits; query checks all `k`. False
positive rate `p ~ (1 - e^{-kn/m})^k`, minimized at `k = (m/n) ln 2`, which gives `m/n = -ln p / (ln 2)^2`. Sizing
example: 100M keys at 1% is 959.6M bits, about 120 MB, with `k = 7`: versus roughly 800 MB for the raw 8-byte keys
and several GB in a hash set with overhead. Where it earns its keep: LSM trees check a per-SSTable Bloom filter
before touching disk (Bigtable paper, 2006; RocksDB, Cassandra, HBase), CDNs avoid caching "one-hit wonders" by
caching only on the second request, web crawlers skip seen URLs, and Parquet row groups can carry Bloom filters
for point-lookup skipping. Pitfalls: it saturates if you insert more than `n` (FPR rises steeply, so size for
growth or use a scalable variant), and a "no" is certain while a "yes" must be confirmed against the real
store if correctness matters.

**HyperLogLog mechanics.** Hash each item to 64 bits. The first `p` bits choose a register among `m = 2^p`;
in the remaining bits count the leading zeros plus 1 (the **rank**); each register keeps the maximum rank
seen. Seeing a rank-`r` hash happens with probability `2^-r`, so the max rank estimates `log2(n/m)`. The
estimator is `alpha_m * m^2 / sum(2^-M_j)` (a harmonic mean, which dampens outliers), with a linear-counting
correction at small cardinalities. Because merge is register-wise max, sketches per hour or per shard combine
into daily or global distinct counts: **unions are exact in the sketch sense, but intersections are not
supported**, and you cannot subtract. Redis `PFADD/PFCOUNT` uses 16,384 registers and about 12 KB with 0.81%
standard error. Do not use HLL where an exact count is contractually required (billing).

**Count-min mechanics.** A `d x w` table of counters; update increments one counter in each row selected by
that row's hash; the estimate is the minimum across rows. Collisions only add, so the estimate never
undercounts, and `eps = e/w`, `delta = e^-d` bound the overcount. It is poor on a flat distribution (the
error `eps*N` swamps small counts) and excellent for heavy hitters in skewed streams, which is exactly where you
use it (hot key detection, trending queries).

### 11.3 Geospatial indexing

Two numbers ordered columns cannot answer "within 2 km": a B-tree on `(lat, lon)` can range on lat OR lon
efficiently, not the 2-D box. The fix is to map 2-D space to 1-D keys that preserve locality.

* **Geohash** (Niemeyer, 2008): alternately bisect longitude and latitude, interleave the bits, encode 5
  bits per base-32 character. A prefix is a bounding cell; longer is smaller. Approximate cell sizes at the
  equator: 4 chars is 39 km x 19.5 km; 5 is 4.9 km x 4.9 km; 6 is 1.2 km x 0.61 km; 7 is 153 m x 153 m; 8 is 38 m x
  19 m. Prefix queries make it work in any B-tree or KV store (`WHERE geohash LIKE '9q8yy%'`). **Pitfalls:**
  *boundary effect* (two points 5 m apart across a cell edge can share no prefix; cells adjacent across the equator or prime meridian share no
  prefix at all), so you must query the cell **plus its 8 neighbors** and then
  filter by true distance; cell width shrinks toward the poles; the cells are not equal-area.
* **Quadtree.** Recursively split a square into 4 until a cell holds at most `cap` points: dense cities get deep
  trees, oceans stay shallow. A good in-memory index for non-uniform density; harder to persist than a fixed-grid key.
* **S2** (Google) projects the sphere onto a cube, orders cells along a Hilbert curve (better locality than
  the Z-order of geohash), 64-bit cell IDs, hierarchical levels 0-30, and a **region coverer** that approximates
  a circle or polygon by a small set of cell ID ranges. **H3** (Uber) uses hexagonal cells at 16 resolutions:
  all neighbors are equidistant (six, not eight with different distances), which is better for smoothing, demand
  heat maps and radius approximations ("k-ring").
* The query recipe is always the same: (1) cover the search region with cells, (2) fetch candidates for those
  cell keys (an index lookup or key range scan), (3) filter by exact distance (haversine) and sort.
  PostGIS with a GiST (R-tree) index is the alternative when you want exact geometry in the database.

## 12. Rust examples

All snippets are std-only, use edition 2024, and were compiled and run with `rustc --edition 2024`. They are
mechanisms, not libraries: a production system would use a vetted hash (the splitmix64 finalizer below is
deterministic but not cryptographic or DoS-resistant) and handle serialization.

### 12.1 Bloom filter with Kirsch-Mitzenmacher double hashing

Deriving all `k` indexes from two hash values (`g_i = h1 + i*h2`) preserves the asymptotic false-positive rate
(Kirsch and Mitzenmacher, 2006) and costs two hashes instead of `k`.

```rust
/// 64-bit finalizer (splitmix64). Deterministic; not cryptographic.
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

struct Bloom {
    bits: Vec<u64>,
    m: u64, // number of bits
    k: u32, // number of probes
}

impl Bloom {
    /// Size for n expected items and target false-positive rate p.
    fn with_rate(n: usize, p: f64) -> Self {
        let ln2 = std::f64::consts::LN_2;
        let m = (-(n as f64) * p.ln() / (ln2 * ln2)).ceil() as u64;
        let k = ((m as f64 / n as f64) * ln2).round().max(1.0) as u32;
        Bloom { bits: vec![0; m.div_ceil(64) as usize], m, k }
    }
    /// Kirsch-Mitzenmacher: derive k indexes from two hashes, g_i = h1 + i*h2.
    fn indexes(&self, key: u64) -> impl Iterator<Item = u64> + use<'_> {
        let h1 = mix(key);
        let h2 = mix(h1) | 1; // odd, so the stride is never 0
        (0..self.k as u64).map(move |i| h1.wrapping_add(i.wrapping_mul(h2)) % self.m)
    }
    fn insert(&mut self, key: u64) {
        let idx: Vec<u64> = self.indexes(key).collect();
        for i in idx {
            self.bits[(i / 64) as usize] |= 1 << (i % 64);
        }
    }
    fn contains(&self, key: u64) -> bool {
        self.indexes(key).all(|i| self.bits[(i / 64) as usize] & (1 << (i % 64)) != 0)
    }
}

fn main() {
    let n = 1_000_000;
    let mut b = Bloom::with_rate(n, 0.01);
    for k in 0..n as u64 {
        b.insert(k);
    }
    assert!((0..n as u64).all(|k| b.contains(k))); // no false negatives, ever
    let fp = (n as u64..n as u64 + 1_000_000).filter(|&k| b.contains(k)).count();
    println!("m={} bits ({:.2} bits/key), k={}, measured fpr={:.4}",
        b.m, b.m as f64 / n as f64, b.k, fp as f64 / 1e6);
}
```

Run output on this machine: 9,585,059 bits (9.59 bits/key), `k = 7`, measured false-positive rate 1.03% on
1M never-inserted keys, and zero false negatives. Lab 5 repeats this at 100M keys and measures memory and
cache-miss cost (each probe is a random memory access, so `k` probes means roughly `k` cache misses; a
*blocked* Bloom filter confines all `k` bits to one 64-byte cache line at a small FPR penalty).

### 12.2 HyperLogLog

```rust
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

struct Hll {
    p: u32,
    regs: Vec<u8>, // m = 2^p registers; each holds max rank (<= 64-p+1 <= 61)
}

impl Hll {
    fn new(p: u32) -> Self {
        assert!((4..=18).contains(&p));
        Hll { p, regs: vec![0; 1 << p] }
    }
    fn add(&mut self, key: u64) {
        let h = mix(key);
        let idx = (h >> (64 - self.p)) as usize; // top p bits pick the register
        let rest = h << self.p;                  // remaining 64-p bits, left-aligned
        let rank = (rest.leading_zeros() + 1).min(64 - self.p + 1) as u8;
        if rank > self.regs[idx] {
            self.regs[idx] = rank;
        }
    }
    /// Mergeable: register-wise max gives the sketch of the union.
    fn merge(&mut self, other: &Hll) {
        assert_eq!(self.p, other.p);
        for (a, b) in self.regs.iter_mut().zip(&other.regs) {
            *a = (*a).max(*b);
        }
    }
    fn estimate(&self) -> f64 {
        let m = self.regs.len() as f64;
        let alpha = match self.regs.len() {
            16 => 0.673,
            32 => 0.697,
            64 => 0.709,
            _ => 0.7213 / (1.0 + 1.079 / m),
        };
        let sum: f64 = self.regs.iter().map(|&r| 2f64.powi(-(r as i32))).sum();
        let raw = alpha * m * m / sum;
        let zeros = self.regs.iter().filter(|&&r| r == 0).count();
        if raw <= 2.5 * m && zeros > 0 {
            m * (m / zeros as f64).ln() // linear counting for small cardinalities
        } else {
            raw
        }
    }
}

fn main() {
    let mut h = Hll::new(14); // 16384 registers, ~16 KiB here, std error ~ 1.04/128 = 0.81%
    let n = 5_000_000u64;
    for k in 0..n {
        h.add(k);
    }
    let e = h.estimate();
    println!("true={n} est={e:.0} err={:.3}%", 100.0 * (e - n as f64) / n as f64);
    let mut a = Hll::new(14);
    let mut b = Hll::new(14);
    for k in 0..1_000_000u64 { a.add(k); }
    for k in 500_000..1_500_000u64 { b.add(k); }
    a.merge(&b);
    println!("union est={:.0} (true 1500000)", a.estimate());
}
```

At `p = 14` the standard error is `1.04/sqrt(16384) = 0.81%`. One run happened to land at 0.04% for 5M keys; any single
estimate can sit 2 sigma (about 1.6%) from the truth, so judge accuracy over many trials (Lab 5), not one.
Note the `rank.min(...)` guard: when the remaining bits are all zero, `leading_zeros()` would report 64.

### 12.3 Count-min sketch

```rust
fn mix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E3779B97F4A7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

struct CountMin {
    w: usize,
    d: usize,
    table: Vec<u32>, // d rows of w counters
}

impl CountMin {
    /// error <= eps * N with probability >= 1 - delta
    fn new(eps: f64, delta: f64) -> Self {
        let w = (std::f64::consts::E / eps).ceil() as usize;
        let d = (1.0 / delta).ln().ceil() as usize;
        CountMin { w, d, table: vec![0; w * d] }
    }
    fn slot(&self, row: usize, key: u64) -> usize {
        row * self.w + (mix(key ^ mix(row as u64 + 1)) % self.w as u64) as usize
    }
    fn add(&mut self, key: u64, n: u32) {
        for r in 0..self.d {
            let s = self.slot(r, key);
            self.table[s] = self.table[s].saturating_add(n);
        }
    }
    /// Never underestimates; overestimates by collisions.
    fn estimate(&self, key: u64) -> u32 {
        (0..self.d).map(|r| self.table[self.slot(r, key)]).min().unwrap()
    }
}

fn main() {
    let mut cms = CountMin::new(0.0005, 0.01); // w=5437, d=5
    let mut exact = std::collections::HashMap::new();
    let mut total = 0u64;
    // skewed stream: key = floor(1e5 / (1 + r)) style heavy head
    let mut s = 12345u64;
    for _ in 0..2_000_000 {
        s = mix(s);
        let u = (s >> 11) as f64 / (1u64 << 53) as f64;
        let key = (1.0 / (1.0 - u * 0.99999)).floor() as u64; // heavy-tailed
        cms.add(key, 1);
        *exact.entry(key).or_insert(0u32) += 1;
        total += 1;
    }
    let bound = 0.0005 * total as f64;
    let mut worst = 0u32;
    for (&k, &c) in &exact {
        let e = cms.estimate(k);
        assert!(e >= c, "CMS must not underestimate");
        worst = worst.max(e - c);
    }
    println!("w={} d={} bytes={} worst overcount={} (bound {:.0})",
        cms.w, cms.d, cms.table.len() * 4, worst, bound);
}
```

With `eps = 0.0005` and `delta = 0.01` the table is 5,437 x 5 counters, 106 KB, for a 2M-event heavy-tailed
stream whose worst overcount was 2 against a bound of 1,000. The bound is loose in practice for heavy
hitters and tight only for adversarial inputs. Note what the sketch cannot do: it cannot enumerate keys, so
pair it with a candidate heap if you need top-K.

### 12.4 Inverted index with BM25

```rust
use std::collections::HashMap;

fn tokenize(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect()
}

#[derive(Default)]
struct Index {
    postings: HashMap<String, Vec<(u32, u32)>>, // term -> [(doc_id, tf)], doc_id ascending
    doc_len: Vec<u32>,
}

impl Index {
    fn add(&mut self, text: &str) -> u32 {
        let id = self.doc_len.len() as u32;
        let toks = tokenize(text);
        self.doc_len.push(toks.len() as u32);
        let mut tf: HashMap<&str, u32> = HashMap::new();
        for t in &toks {
            *tf.entry(t.as_str()).or_default() += 1;
        }
        for (t, f) in tf {
            self.postings.entry(t.to_string()).or_default().push((id, f));
        }
        id
    }

    /// BM25 as in Lucene: idf = ln(1 + (N - df + 0.5)/(df + 0.5)), k1=1.2, b=0.75.
    fn search(&self, query: &str, top_k: usize) -> Vec<(u32, f64)> {
        let (k1, b) = (1.2, 0.75);
        let n = self.doc_len.len() as f64;
        let avgdl = self.doc_len.iter().map(|&l| l as f64).sum::<f64>() / n;
        let mut scores: HashMap<u32, f64> = HashMap::new();
        for term in tokenize(query) {
            let Some(list) = self.postings.get(&term) else { continue };
            let df = list.len() as f64;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            for &(doc, tf) in list {
                let tf = tf as f64;
                let dl = self.doc_len[doc as usize] as f64;
                let norm = tf * (k1 + 1.0) / (tf + k1 * (1.0 - b + b * dl / avgdl));
                *scores.entry(doc).or_default() += idf * norm; // disjunctive (OR) match
            }
        }
        let mut v: Vec<_> = scores.into_iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap().then(a.0.cmp(&b.0)));
        v.truncate(top_k);
        v
    }
}

fn main() {
    let mut ix = Index::default();
    let docs = [
        "red running shoes for men",
        "blue running shorts",
        "red wine glass set, set of six glasses",
        "trail running shoes, waterproof, red or black running shoes",
        "kitchen knife set",
    ];
    for d in docs { ix.add(d); }
    for (doc, score) in ix.search("red running shoes", 3) {
        println!("doc {doc} score {score:.3}: {}", docs[doc as usize]);
    }
    assert_eq!(ix.search("red running shoes", 1)[0].0, 3);
}
```

Read the output: document 3 repeats "running" and "shoes" and still beats document 0 only narrowly (2.09
versus 2.04), because `k1` saturates repeated terms and `b` penalizes document 3's greater length. That is
the BM25 design working. A real engine adds: positions for phrases, skip lists and block-compressed postings,
top-K evaluation with dynamic pruning (WAND / block-max WAND) so it need not score every posting, and
immutable segments merged in the background.

### 12.5 Event-time windows with a watermark

```rust
use std::collections::BTreeMap;

/// Event-time tumbling windows with a bounded-out-of-orderness watermark.
/// watermark = max_event_time_seen - allowed_lateness. A window [s, s+size)
/// is finalized once watermark >= s+size. Events for finalized windows are
/// "late" and routed to a side output instead of being silently dropped.
struct Tumbling {
    size: u64,
    lateness: u64,
    max_ts: u64,
    open: BTreeMap<u64, u64>, // window start -> count
    late: Vec<u64>,
}

impl Tumbling {
    fn new(size: u64, lateness: u64) -> Self {
        Tumbling { size, lateness, max_ts: 0, open: BTreeMap::new(), late: vec![] }
    }
    fn watermark(&self) -> u64 {
        self.max_ts.saturating_sub(self.lateness)
    }
    /// Returns windows finalized by this event, as (start, count).
    fn on_event(&mut self, ts: u64) -> Vec<(u64, u64)> {
        let start = ts - ts % self.size;
        if start + self.size <= self.watermark() {
            self.late.push(ts);
        } else {
            *self.open.entry(start).or_default() += 1;
        }
        self.max_ts = self.max_ts.max(ts);
        let wm = self.watermark();
        let ready: Vec<u64> = self.open.range(..).map(|(&s, _)| s)
            .take_while(|s| s + self.size <= wm).collect();
        ready.into_iter().map(|s| (s, self.open.remove(&s).unwrap())).collect()
    }
}

/// Sliding windows: one event belongs to size/slide windows.
fn sliding_starts(ts: u64, size: u64, slide: u64) -> Vec<u64> {
    let last = ts - ts % slide;
    let mut v = vec![];
    let mut s = last as i64;
    while s > ts as i64 - size as i64 {
        if s >= 0 { v.push(s as u64); }
        s -= slide as i64;
    }
    v.reverse();
    v
}

fn main() {
    let mut w = Tumbling::new(10, 5);
    // event times in arrival order: mostly increasing, some disorder, one very late
    for ts in [1, 4, 12, 9, 15, 3, 22, 31, 8] {
        for (s, c) in w.on_event(ts) {
            println!("emit window [{s},{}) count={c}", s + 10);
        }
    }
    println!("late side output: {:?}, open: {:?}", w.late, w.open);
    assert_eq!(w.late, vec![3, 8]);
    assert_eq!(sliding_starts(12, 10, 5), vec![5, 10]);
}
```

Trace it: with size 10 and lateness 5, event `12` raises the watermark to 7, event `15` to 10, closing window
`[0,10)` with the three events seen so far (1, 4, 9). Event `3` arrives after that and is routed to the late
side output rather than silently dropped; `8` likewise. Events `22` and `31` leave windows `[20,30)` and `[30,40)`
open, because the watermark (26) has not passed their ends. The sliding helper shows why sliding windows
multiply state: an event at `t=12` with size 10, slide 5 belongs to windows starting at 5 and 10.

### 12.6 Geohash encoder with neighbors

```rust
const B32: &[u8; 32] = b"0123456789bcdefghjkmnpqrstuvwxyz";

fn encode(lat: f64, lon: f64, precision: usize) -> String {
    let (mut lat_r, mut lon_r) = ((-90.0, 90.0), (-180.0, 180.0));
    let (mut out, mut bits, mut nbits, mut even) = (String::new(), 0u8, 0, true);
    while out.len() < precision {
        let (r, v) = if even { (&mut lon_r, lon) } else { (&mut lat_r, lat) };
        let mid = (r.0 + r.1) / 2.0;
        bits <<= 1;
        if v >= mid { bits |= 1; r.0 = mid } else { r.1 = mid }
        even = !even;
        nbits += 1;
        if nbits == 5 {
            out.push(B32[bits as usize] as char);
            bits = 0;
            nbits = 0;
        }
    }
    out
}

/// Returns (lat_min, lat_max, lon_min, lon_max) of the cell.
fn decode_bbox(hash: &str) -> (f64, f64, f64, f64) {
    let (mut lat_r, mut lon_r) = ((-90.0, 90.0), (-180.0, 180.0));
    let mut even = true;
    for c in hash.bytes() {
        let v = B32.iter().position(|&b| b == c).expect("bad geohash char");
        for i in (0..5).rev() {
            let r = if even { &mut lon_r } else { &mut lat_r };
            let mid = (r.0 + r.1) / 2.0;
            if (v >> i) & 1 == 1 { r.0 = mid } else { r.1 = mid }
            even = !even;
        }
    }
    (lat_r.0, lat_r.1, lon_r.0, lon_r.1)
}

/// The 8 neighbours, found by re-encoding the centre shifted by one cell.
fn neighbours(hash: &str) -> Vec<String> {
    let (a, b, c, d) = decode_bbox(hash);
    let (dlat, dlon) = (b - a, d - c);
    let (clat, clon) = ((a + b) / 2.0, (c + d) / 2.0);
    let mut v = vec![];
    for dy in [-1.0, 0.0, 1.0] {
        for dx in [-1.0, 0.0, 1.0] {
            if dx == 0.0 && dy == 0.0 { continue; }
            let lat = clat + dy * dlat;
            if !(-90.0..=90.0).contains(&lat) { continue; }
            let mut lon = clon + dx * dlon;
            if lon > 180.0 { lon -= 360.0 }
            if lon < -180.0 { lon += 360.0 }
            v.push(encode(lat, lon, hash.len()));
        }
    }
    v
}

fn main() {
    // Well-known test vector: (57.64911, 10.40744) -> "u4pruydqqvj"
    assert_eq!(encode(57.64911, 10.40744, 11), "u4pruydqqvj");
    let h = encode(37.7749, -122.4194, 6);
    let (a, b, c, d) = decode_bbox(&h);
    println!("{h} cell: {:.4}..{:.4} lat, {:.4}..{:.4} lon", a, b, c, d);
    println!("neighbours: {:?}", neighbours(&h));
    assert_eq!(neighbours(&h).len(), 8);
}
```

The assertion uses the standard published test vector `(57.64911, 10.40744) -> u4pruydqqvj`. A proximity
search is: encode the query point at a precision whose cell is at least the search radius, take the cell and
its 8 neighbors, fetch candidates by those 9 prefixes, then filter by haversine distance. Lab 6 builds this
end to end and measures candidate-to-result ratio per precision.

## 13. Delivery and cost: CDN, edge, media pipelines

**CDN and edge storage.** A CDN caches responses at edge points of presence close to users, which cuts
latency (a 150 ms intercontinental round trip becomes about 20 ms) and shields the origin. Mechanics: the **cache
key** (URL plus selected headers/query params; normalize it or you fragment the cache), TTL from
`Cache-Control`, **tiered caching / origin shield** (edges miss to a regional parent, not the origin, so the origin
sees one request per object per region instead of one per edge), **request collapsing** (concurrent misses
for one key produce one origin fetch), and invalidation (purge by key or tag, slow and rate limited; prefer
**immutable, content-hashed URLs** with `Cache-Control: max-age=31536000, immutable`, making invalidation
unnecessary). Presigned URLs defeat caching unless the signature is excluded from the cache key; use the CDN's
own signed URLs/cookies for private content. Hit ratio follows module 06's Zipf curve: media catalogs
are long-tailed, so expect 90-99% on hot assets and poor ratios on the tail; measure *byte* hit ratio, not just
request hit ratio, because it determines egress cost.

**Media pipelines.** Upload goes direct to object storage (3.2); the object-created event goes on a queue;
workers transcode, thumbnail, scan and extract metadata; outputs land under deterministic keys derived from the
source hash (retries overwrite, never duplicate); state (`uploaded, processing, ready, failed`) lives in the OLTP
database. Needs: at-least-once queue plus idempotent workers, visibility timeout above p99 job time, separate
queues per job class (a 2-hour transcode must not starve 200 ms thumbnails), a dead-letter queue after max
attempts, and adaptive-bitrate renditions cut into 2-6 s segments so the CDN caches them independently.

**Cost modeling.** Model four terms before choosing an architecture: storage (GB-month x tier), compute
(node-hours), requests (per-1,000 fees) and egress (GB out); then ask which dominates at 10x scale. Example: 100M
events/day at 100 B is 3.6 TB/year raw, about 450 GB at 8x compression, roughly $10/month in object storage
(approximate); dashboard compute, not storage, is the bill. A 5M-product index at about 2 KB/doc is 10 GB
plus 2-3x index overhead; replicas and peak QPS drive cost.

## 14. Trade-off summary

| Decision | Option A | Option B | Choose A when | Choose B when |
|---|---|---|---|---|
| Analytics store | Postgres (partitioned, indexed) | Columnar OLAP (ClickHouse) | < ~100M rows, low concurrency, one system desired | Billions of rows, many concurrent scans, OLTP must be shielded |
| Search store | Postgres FTS (`tsvector`, GIN) | Elasticsearch/OpenSearch | Simple keyword search, small corpus, strong consistency with source | Ranking, facets, typo tolerance, typeahead, scale-out |
| Durability scheme | 3x replication | Erasure coding | Hot, small, latency-sensitive | Warm/cold, large, cost-sensitive |
| Freshness | Streaming | Batch | Sub-minute decisions or dashboards | Correctness first, hours of latency acceptable |
| Aggregation | Exact | Sketch (HLL/CMS) | Billing, audit | Dashboards, abuse detection, high cardinality |
| Search sync | Dual write | CDC / outbox | Never (it diverges) | Always, with idempotent indexing and a rebuild path |

## 15. Failure modes at a glance

| System | Symptom | Likely cause | First check | Mitigation |
|---|---|---|---|---|
| ClickHouse | Inserts rejected, "too many parts" | Tiny inserts outpacing merges | `system.parts` count per partition | Batch inserts, async inserts, coarser partitions |
| Elasticsearch | Cluster `yellow`/`red`, slow | Unassigned shards, over-sharding, heap pressure | `_cluster/health`, `_cat/shards`, GC logs | Fewer larger shards, more nodes, reduce mappings |
| Elasticsearch | Newly indexed doc not found | Refresh interval, or analysis mismatch | `_refresh`, `_analyze` on both sides | Know the 1 s NRT; fix analyzers |
| Stream job | Counts too low | Watermark too aggressive, late events dropped | Late-event counter | Larger lateness, correction path |
| Batch | Rerun doubles totals | Append-based non-idempotent output | Compare run N vs N+1 | Overwrite partition atomically |
| CDC | Primary disk fills | Stalled replication slot | Slot `restart_lsn` lag | `max_slot_wal_keep_size`, alert on lag |
| Object store | 503 SlowDown | Hot prefix | Request rate per prefix | Backoff with jitter, spread keys |
| Object store | Cost spike | Egress or tiny objects | Billing by usage type | CDN, compaction, lifecycle rules |
| Bloom filter | FPR creeps up | Inserts exceeded design `n` | Fill ratio of set bits (~50% at design) | Resize and rebuild, scalable Bloom |

## 16. Labs and project map

`labs.md` contains six core labs in this order (more may follow as extras); `project.md` ties them together.

1. **MinIO** (`minio.yml`, port 9000): multipart upload, resume after a killed client, presigned GET/PUT, expiry and tamper tests.
2. **ClickHouse vs Postgres** (`clickhouse.yml`, `postgres.yml`): the same analytical queries over `sdm gen events --count 100m`; effect of `ORDER BY`, partitions, Parquet export.
3. **Elasticsearch** (`elasticsearch.yml`): index `sdm gen products --count 5m`; compare analyzers, BM25 parameters, shard counts; measure relevance and latency.
4. **Stream windowing with late events** (any language; files or `kafka.yml`): `sdm gen events` plus disorder; vary lateness, measure drops versus latency against the batch truth.
5. **Bloom, HLL and count-min** on 100M keys (`sdm gen keys`): accuracy and memory.
6. **Geohash proximity search** build: precision versus candidates versus recall near cell borders.

The **project** (`project.md`): an analytics and search backend for an e-commerce site. Ingest 100M clickstream events
and a 5M-product catalog; serve dashboard queries under a latency budget from an OLAP store; serve product
search with typeahead from a search store; run a daily batch plus hourly streaming aggregation, and a
reconciliation job proving both agree within a stated tolerance. It ends with the design document.

## 17. Day-by-day plan (1.5-3 h per day; 8 days)

| Day | Focus | Do |
|---|---|---|
| 1 | Object storage and durability (Sections 3, 13) | Read 3 and 13. Work the durability math by hand for RS(6,3) and RS(12,4). Do `drills.md` object-storage and cost drills. Start Lab 1: MinIO multipart and presigned flows. |
| 2 | Formats and OLAP (Sections 4, 5, 6) | Read. Lab 2 setup: generate 100M events, load into ClickHouse and Postgres. Run queries cold and warm. Record all timings. |
| 3 | OLAP experiments | Finish Lab 2: vary `ORDER BY`, partitioning, add a rollup; explain *why* each timing changed using granules read. Do the "too many parts" break-it step. |
| 4 | Search (Section 7) | Read 7. Run the Rust BM25 example, change `k1`, `b`; Lab 3: index 5M products, compare analyzers and shard counts, measure latency and zero-result rate. |
| 5 | Probabilistic structures and geo (Section 11) | Read. Lab 5 (Bloom/HLL/CMS at 100M keys), Lab 6 (geohash search). Drills on sizing. |
| 6 | Batch and stream (Sections 9, 10) | Read. Lab 4 with generated late events: vary lateness, plot drops vs latency. Drills on exactly-once and idempotency. |
| 7 | Project build | Project milestones 1-3: ingest, OLAP dashboards, search with typeahead. |
| 8 | Project finish and review | Project milestones 4-5: batch + stream aggregation and reconciliation; write the design document; take `review.md` and score yourself against the interview rubric. |

If time is short, the non-negotiable core is Labs 2, 3 and 4 and the reconciliation milestone.

## 18. Anti-patterns and interview traps

1. **Elasticsearch as the system of record.** It has no cross-document transactions and has historically
   lost data under partitions in older versions; treat it as a derived, rebuildable index.
2. **Dual writes to the database and the search index.** The second write fails or reorders and the two diverge
   silently. Use CDC or an outbox, idempotent indexing by document ID and version, and a periodic full-diff
   reconciliation.
3. **Row-at-a-time inserts into ClickHouse (or into a lake).** Creates thousands of tiny parts or files.
5. **Choosing "real-time" without a latency requirement.** Streaming costs 3-10x more engineering than batch
   (state, watermarks, replay). Ask who acts on the number, and within how long.
7. **Claiming "exactly-once" without naming the sink contract.** Interviewers want: at-least-once plus
   idempotent upsert or transactional commit, and what happens on a lost ack.
8. **Non-idempotent batch jobs** (appends, `now()` inside tasks) that cannot be safely retried or backfilled.
9. **Unbounded label cardinality** in a time-series database.
11. **Using sketches where exactness is contractual** (billing), or forgetting that HLL has no intersection
    or deletion and Bloom filters have no deletion.
12. **Geohash radius search with a single cell.** Misses neighbors across cell borders; always query 9
    cells then filter by true distance.
14. **Proxying uploads through the application tier** instead of presigned multipart direct to storage.
15. **Never testing the rebuild.** If you have not rebuilt the serving store from scratch, you do not know
    your recovery time.

Interview prompts you should be able to handle after this module: "Design typeahead for 100M queries/day",
"Design an analytics pipeline for a clickstream with a dashboard at 1 s freshness", "Design Dropbox/YouTube
upload and processing", "Design nearby-friends / proximity search", "Count unique viewers of a video with
billions of views", "How would you detect duplicate files across a petabyte store?".

## 19. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (2017): chapters 3 (storage and retrieval, columnar), 10
  (batch), 11 (stream), and 12 (the future of data systems / derived data).
* Alex Petrov, *Database Internals* (2019): LSM trees, B-trees, storage engines.
* Tyler Akidau, Slava Chernyak, Reuven Lax, *Streaming Systems* (2018); Akidau et al., "The Dataflow Model: A
  Practical Approach to Balancing Correctness, Latency, and Cost in Massive-Scale, Unbounded, Out-of-Order Data
  Processing", VLDB 2015.
* Jeffrey Dean, Sanjay Ghemawat, "MapReduce: Simplified Data Processing on Large Clusters", OSDI 2004.
* Sergey Melnik et al., "Dremel: Interactive Analysis of Web-Scale Datasets", VLDB 2010.
* Daniel Abadi, Samuel Madden, Nabil Hachem, "Column-Stores vs. Row-Stores: How Different Are They Really?",
  SIGMOD 2008; Mike Stonebraker et al., "C-Store: A Column-oriented DBMS", VLDB 2005.
* Michael Armbrust et al., "Delta Lake: High-Performance ACID Table Storage over Cloud Object Stores", VLDB 2020;
  "Lakehouse: A New Generation of Open Platforms that Unify Data Warehousing and Advanced Analytics", CIDR 2021.
* Philippe Flajolet et al., "HyperLogLog: the analysis of a near-optimal cardinality estimation algorithm", 2007;
  Stefan Heule, Marc Nunkesser, Alexander Hall, "HyperLogLog in Practice", EDBT 2013.
* Graham Cormode, S. Muthukrishnan, "An Improved Data Stream Summary: The Count-Min Sketch and its Applications", 2005.
* Burton Bloom, "Space/Time Trade-offs in Hash Coding with Allowable Errors", CACM 1970; Adam Kirsch and Michael
  Mitzenmacher, "Less Hashing, Same Performance: Building a Better Bloom Filter", 2006.
* Yu. A. Malkov, D. A. Yashunin, "Efficient and robust approximate nearest neighbor search using Hierarchical
  Navigable Small World graphs", IEEE TPAMI 2018.
* Stephen Robertson, Hugo Zaragoza, "The Probabilistic Relevance Framework: BM25 and Beyond", 2009; Manning,
  Raghavan, Schutze, *Introduction to Information Retrieval* (2008).
* Tuomas Pelkonen et al., "Gorilla: A Fast, Scalable, In-Memory Time Series Database", VLDB 2015.
* Subramanian Muralidhar et al., "f4: Facebook's Warm BLOB Storage System", OSDI 2014; Cheng Huang et al.,
  "Erasure Coding in Windows Azure Storage", USENIX ATC 2012.
* Product documentation (authoritative for exact behaviour and current limits): Amazon S3 User Guide, ClickHouse
  documentation (MergeTree), Elasticsearch Reference, Apache Parquet format specification, Debezium documentation.
