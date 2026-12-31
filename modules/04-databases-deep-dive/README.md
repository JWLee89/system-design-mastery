# Module 04: Databases deep dive: storage engines, indexes, transactions, query processing

Every system you design in this curriculum eventually reduces to "put bytes somewhere, get them back
correctly, quickly, and after a crash". The database is where that contract is enforced. Staff-level
engineers are distinguished here by one thing: they can predict what a database will do (which pages it will
touch, which locks it will take, what survives `kill -9`) from first principles, instead of discovering it
during an incident. This module is the mechanism-level companion to the modeling and trade-off work in the
neighboring modules. It uses PostgreSQL 16 as the reference engine (the Compose stack in
`infra/compose/postgres.yml`) and contrasts it with InnoDB and with LSM engines (RocksDB, Cassandra) where
the contrast teaches something.

Prerequisites: SQL fluency (joins, aggregates, `EXPLAIN`), the `sdm` toolbox built (`tools/CONTRACT.md`), Docker.

**How to read the numbers.** Quantities marked "approx." depend on hardware, version or data shape. The
labs tell you how to measure them on your machine; trust your measurement over this text. Quantities stated
without a qualifier (8 KB Postgres page, 23-byte tuple header, `deadlock_timeout` default 1 s) are
properties of the system.

## 1. Why this matters: what breaks without it

Failure patterns that this module lets you diagnose in minutes:

* **The 3 a.m. lock pileup.** A harmless `ALTER TABLE` queues behind a 40-minute analytics transaction; every
  later query on that table queues behind the `ALTER`; connection pool exhausts; the site is down although
  nothing is "slow". Cause: lock queue semantics (section 11).
* **The table that grows forever.** A queue-like table with heavy updates reaches 60 GB for 2 GB of live
  data; sequential scans take minutes. Cause: MVCC dead tuples plus a held back xmin horizon (section 8).
* **The double-spend.** Two concurrent checkouts both read "stock = 1", both decrement, both succeed. Cause:
  you assumed `REPEATABLE READ` or a transaction meant "serial". It means neither (sections 9 and 10).
* **The index that was supposed to help.** `WHERE lower(email) = ...` seq-scans 20 M rows because the index is
  on `email`. Or the planner ignores a perfect index because statistics say 40 % of rows match (sections 7 and 12).
* **The "durable" write that vanished.** `synchronous_commit = off`, `fsync = off` or a volume that lies about
  flushes: the database acknowledged a commit that the disk never saw (section 4.4).
* **Connection storms.** 400 app pods x 20 connections = 8,000 backend processes on a 16-core box; throughput
  collapses as connections rise (section 14).

## 2. Mental model

A database is four cooperating subsystems around one invariant: **the log is the truth, everything else is a
cache of the log**.

```mermaid
flowchart TB
  C[Client SQL] --> P[Parser / rewriter / planner]
  P --> E[Executor]
  E --> TM[Transaction manager: MVCC snapshots + locks]
  E --> AM[Access methods: heap + indexes]
  AM --> BP[Buffer pool: 8 KB pages in RAM]
  BP -->|dirty page flush: bgwriter / checkpointer| DF[(Data files)]
  TM -->|every change first| WAL[(WAL: sequential, fsync at commit)]
  BP -.->|"rule: page may be flushed only after its WAL is flushed"| WAL
  WAL -->|crash: redo from last checkpoint| DF
```

Two rules generate most of what follows:

1. **Write-ahead rule.** A modified page may not reach the data file until the log record describing the
   modification is durable. A transaction is committed when its commit record is durable in the log, *not*
   when any data page is written. Random page writes are deferred and batched; the sequential log write is
   the only thing on the commit path.
2. **Pages are the unit of everything.** The disk transfers blocks, the buffer pool caches pages, locks and
   WAL reference page positions, indexes point at `(page, slot)`. Cost is measured in pages touched.

A second analogy: the data files are a *library*, the buffer pool is the *reading desk*, the WAL is the
*librarian's sequential ledger* of every change. After a fire (crash) you rebuild the shelves from the ledger.

## 3. Storage layout: pages, heaps, tuples

### 3.1 The Postgres heap page (8 KB)

```
+--------------------------------------------------------------+
| PageHeader (24 B: LSN, checksum, flags, lower, upper, special)|
| ItemId[1] ItemId[2] ... (4 B each, grows down ->)             |
|                    ...free space...                           |
|            <- tuples grow up from the end: T3 | T2 | T1       |
+--------------------------------------------------------------+
```

* **Line pointers** (4 bytes) give each tuple a stable slot number. A **TID** `(block, offset)` is the
  physical address that every index entry stores. Because the slot is an indirection, the page can compact
  tuple bodies without changing TIDs.
* **Tuple header** is 23 bytes, padded to 24: `xmin`, `xmax` (creating and deleting transaction ids),
  `cmin/cmax`, `ctid` (pointer to the next version), infomask bits, null bitmap. Per-row overhead is therefore
  about 28 bytes (header + line pointer) before any data. A table of 20 M rows with a 40-byte payload is
  roughly `20e6 x (28 + 40 + alignment)` = 1.4 GB, approx.
* Large values (more than about 2 KB) are compressed or moved out of line (TOAST) in chunks of up to about
  2 KB, so wide columns do not bloat the heap but cost extra page reads when fetched.
* `fillfactor` (default 100 for heap, 90 for B-tree leaves) leaves free space for later updates or inserts.
* Data checksums (`initdb --data-checksums`, off by default in 16) detect torn or rotted pages on read.

Heap files are **unordered**: rows are placed wherever there is free space (tracked by the free space map).
`CLUSTER` reorders once; nothing maintains order afterwards. Contrast **InnoDB**, where the table *is* a
B+tree on the primary key (a clustered index) and secondary indexes store the primary key, not a TID. The
consequences: PK range scans in InnoDB are sequential; secondary lookups need two tree descents; a wide or
random primary key (UUIDv4) inflates every secondary index. In Postgres, every index is secondary and points
straight at the heap, and an update that moves a row to a new page must add a new entry to *every* index
(unless HOT, section 8).

### 3.2 The buffer pool and eviction

Postgres `shared_buffers` (the Compose stack sets 256 MB, which is about 32,768 pages) caches pages. Eviction
is **clock sweep**: each buffer has a usage count (capped at 5) incremented on access; a sweeping hand
decrements and evicts at zero. It is cheap on the hot path (no global list lock) and approximates LRU/LFU.
Large sequential scans use a small **ring buffer** (256 KB for seq scans) so one `SELECT *` cannot flush the
working set. InnoDB uses an LRU list split into young and old sublists (new pages enter at the midpoint,
about 3/8 from the tail), solving the same scan-pollution problem.

Postgres also relies on the OS page cache underneath (**double buffering**): a page can sit in both. Typical
guidance is `shared_buffers` around 25 % of RAM and `effective_cache_size` (a planner hint, allocates
nothing) around 50-75 %. Consequence for you: a "cold" measurement and a "warm" measurement differ by
orders of magnitude (an SSD random read is approx. 100 us; a buffer hit is approx. 100 ns), so every
performance claim must say which. `EXPLAIN (ANALYZE, BUFFERS)` shows `shared hit` versus `read`.

### 3.3 Worked sizing

For `orders(id bigint, user_id bigint, status text, total_cents bigint, currency text, created_at timestamptz)`
with 20 M rows from `sdm gen orders --count 20m`: about 8+8+(1+8)+8+(1+3)+8 = approx. 45-60 bytes of data,
plus 28 bytes of overhead and alignment: about 90 bytes per row, so about 90 rows per 8 KB page, so about
220k pages, so approx. 1.8 GB. Check with `pg_relation_size('orders')`. If your estimate is off by more than
30 %, find out why (alignment padding is the usual culprit: ordering columns widest-first saves space).

## 4. Write-ahead log, checkpoints and crash recovery

### 4.1 What the WAL contains

A WAL record is a redo description of a change to specific pages ("insert tuple X into block 811 of relation
R at offset 7"), identified by an **LSN** (log sequence number: a byte offset into the infinite log). Every
page header stores the LSN of the last record applied to it. The WAL is written sequentially in 16 MB
segment files (default), buffered in `wal_buffers`, and flushed (`fdatasync`) at commit.

**Full-page writes.** The first time a page is modified after a checkpoint, Postgres logs the *entire* 8 KB
page image (`full_page_writes = on`). Why: the filesystem or disk may write only part of an 8 KB page if
power fails (a **torn page**, since many devices guarantee only 512 B or 4 KB atomic writes). A redo record
("insert tuple") applied to a torn page produces garbage; a full image overwrites it. This makes the WAL
volume spike right after each checkpoint, and it is the reason a random-UUID insert workload generates far
more WAL than a sequential one (it touches many distinct pages, each of which costs an 8 KB image after
every checkpoint). InnoDB solves the same problem with a **doublewrite buffer** instead.

### 4.2 Checkpoints

A checkpoint (every `checkpoint_timeout`, default 5 min, or when `max_wal_size`, default 1 GB, would be
exceeded) flushes all dirty buffers, then writes a checkpoint record and updates `pg_control` with its
location. Crash recovery starts redo at the **last checkpoint's redo pointer**. Trade-off:

| Setting | Longer interval / bigger `max_wal_size` | Shorter interval |
|---|---|---|
| Crash recovery time | longer (more WAL to replay) | shorter |
| Full-page-image WAL volume | lower (fewer "first touches") | higher |
| Steady-state write spikes | larger, spread by `checkpoint_completion_target` (0.9) | more frequent |
| Disk for WAL | more | less |

Recovery speed is roughly "WAL bytes to replay / replay rate", and replay rate is often 50-300 MB/s
(approx., single process, dominated by random page reads for pages not in cache). That is why recovery after
a crash with 10 GB of WAL since the checkpoint takes minutes, not seconds.

### 4.3 Redo, undo and ARIES

The classic design (ARIES, Mohan et al. 1992) has three crash-recovery phases: **analysis** (find dirty pages
and in-flight transactions), **redo** (repeat history, including changes by transactions that will be rolled
back, so pages return to their exact pre-crash state), **undo** (roll back the losers, logging compensation
records). InnoDB follows this shape with a separate **undo log** that also feeds MVCC.

PostgreSQL has **no undo phase**: an aborted transaction's tuple versions simply stay in the heap with an
`xmin` that the commit log (`pg_xact`) marks aborted, so they are invisible, and vacuum removes them later.
Recovery is therefore redo-only and rollback is O(1) regardless of how much the transaction wrote. The price
is paid later as dead tuples (section 8). This design choice (undo in place versus versions in the heap) is
one of the most important differences between engines.

### 4.4 Durability levels and what fsync really means

A commit is durable when the OS has been told to push the log to stable storage *and the device has obeyed*.

| Level | What a `COMMIT` waits for | Loss window on OS/power crash | Typical use |
|---|---|---|---|
| `synchronous_commit = on` (default) | local WAL `fdatasync` | none | default |
| `remote_write` / `on` with sync standby | standby has written/flushed WAL | none if the primary is lost (given a sync standby) | HA with RPO 0 |
| `remote_apply` | standby has replayed it | none, plus read-your-writes on standby | rare |
| `local` | local flush only, ignore standby | standby may lag | |
| `off` | nothing; WAL writer flushes within about 3 x `wal_writer_delay` (200 ms default) | up to approx. 600 ms of acknowledged commits; **no corruption** | high-rate, loss-tolerant events |
| `fsync = off` | nothing, ever | **unbounded, and the cluster can be corrupted** | throwaway bulk load only |

Cost model: a single client committing serially is limited to `1 / fsync_latency` commits per second.
Approximate fsync latencies: HDD 5-10 ms (a 7,200 rpm platter rotation is 8.3 ms), cloud network block
storage 0.5-2 ms, consumer NVMe 0.05-1 ms (often fast because the drive cache lies), enterprise SSD with
power-loss protection 0.02-0.1 ms. **Group commit** amortizes the cost: while one backend is flushing, others
append their records and share the next flush, so throughput with 64 concurrent committers is far above
`1/latency`. `commit_delay` and `commit_siblings` add deliberate waiting; they rarely help on fast storage.

Pitfalls to know cold:

* **fsync lies.** Drives with volatile write caches and no PLP acknowledge flushes early; some VMs and
  Docker-on-Mac layers do too. On macOS, plain `fsync()` does not flush the drive cache (`F_FULLFSYNC`
  does), which is why Postgres has `wal_sync_method = fsync_writethrough` there. Your Docker Desktop
  numbers test the logic, not real hardware truth.
* **fsyncgate (2018).** After a failed `fsync`, Linux could mark dirty pages clean, so a retry "succeeded"
  without data on disk. Postgres responded by treating an `fsync` failure as fatal (PANIC and crash
  recovery from WAL) rather than retrying. Lesson: durable storage errors must crash the process.
* **File creation durability.** A new file also needs an `fsync` of its parent directory, or the directory
  entry can vanish. Every correct write-then-rename protocol (our LSM sketch, your KV store project) must
  fsync the file, rename, then fsync the directory.
* **The torn tail.** A crash can leave half a record at the end of the log. Each record needs a length and a
  checksum; replay stops at the first invalid record. Section 17.1 has a working example.

## 5. B-trees and B+trees

### 5.1 Structure and the depth math

Postgres B-tree indexes are B+tree variants (Lehman-Yao): internal pages hold separator keys and child
pointers; leaf pages hold `(key, TID)` entries and are chained left and right for range scans. One node = one
8 KB page. **Fanout** is entries per page:

`fanout = floor(usable_page_bytes x fill / entry_bytes)`

For a `bigint` key in Postgres an entry is about 8 (index tuple header) + 8 (key) + 4 (line pointer) = 20
bytes, so about 8,100 x 0.9 / 20 = approx. 365 entries per page at the default 90 % leaf fill. For a 36-byte
text key it is roughly 90-130. Then:

`height = ceil(log_fanout(N))`, e.g. 20 M rows at fanout 365: leaves = 20e6 / 365 = approx. 55k pages
(approx. 430 MB), their parent level = 55k / 365 = approx. 150 pages, one root. **Three levels** (root, one
internal level, leaves). At 2 B rows it is still four. The root and the internal level (about 1.2 MB) stay
cached, so a point lookup costs about one cold leaf read plus one heap read: approx. 2 random IOs, that is
approx. 0.2 ms on SSD and approx. 20 ms on an HDD. This is why "an index lookup is O(log N)" is true and
nearly useless: the real number is the count of *uncached* pages, which is 1-2.

```mermaid
flowchart TB
  R["root page: keys 1000 | 5000"] --> I1["internal: 1..999"]
  R --> I2["internal: 1000..4999"]
  R --> I3["internal: 5000+"]
  I2 --> L1["leaf: (1000,tid) (1004,tid) ..."]
  I2 --> L2["leaf: (2210,tid) ..."]
  L1 <--> L2
```

### 5.2 Insert, split, and write amplification

An insert descends to the leaf and adds the entry. If the page is full, it **splits**: a new page is
allocated, roughly half the entries move, a separator is inserted into the parent (which may split in turn;
a root split is the only way the tree grows taller). Properties:

* **Sequential keys** (bigserial, time-ordered ids) always hit the rightmost leaf. Postgres detects this and
  splits it unevenly, leaving the left page about 90 % full (the fillfactor). Dense, cache friendly: only one
  hot page.
* **Random keys** (UUIDv4, hashes) hit a uniformly random leaf. Every insert dirties a random page, so the
  working set is the whole index, full-page images multiply, and steady-state leaf fill converges to about
  ln 2 = approx. 69 %, so the index is about 30-45 % larger than the sequential equivalent. A time-ordered
  UUID (v7) restores locality; this is a concrete, measurable reason to choose one (Lab 5).
* **Write amplification.** Changing one 100-byte row dirties one 8 KB heap page (80x), each affected index
  page (8 KB each), and, after a checkpoint, logs full images of all of them. A row with 5 indexes can write
  50-100 KB of physical I/O for 100 bytes of logical change. This is the number LSM trees attack.
* **Deletes** mark entries dead; pages are reclaimed only when empty (B-trees rarely merge pages), so an
  index that has seen heavy churn is bloated until `REINDEX` (use `REINDEX CONCURRENTLY`).

### 5.3 What B-trees are good at

Equality, ranges, `ORDER BY` (the index delivers sorted output; no sort needed), `MIN/MAX`, prefix `LIKE 'abc%'`
(only with the `C` collation or `text_pattern_ops`), and uniqueness enforcement. They are **not** good at:
suffix or infix text search, multi-valued columns, geometry, or very low-selectivity columns.

## 6. LSM trees

### 6.1 Mechanism

An LSM (log-structured merge) tree never updates in place. Writes go to (1) a WAL for durability and (2) an
in-memory sorted **memtable**. When the memtable is full (e.g., 64 MB), it is frozen and flushed as an
immutable sorted file, an **SSTable**, with one sequential write. A read checks the memtable, then SSTables
newest to oldest. **Deletes are tombstones** that shadow older versions until compaction drops both. Background
**compaction** merges SSTables to bound the number of files a read must check and to discard overwritten data.

```mermaid
flowchart LR
  W[write] --> WAL[(WAL)]
  W --> M[Memtable: sorted, in RAM]
  M -->|full: flush, sequential| L0["L0: overlapping SSTables"]
  L0 -->|compaction| L1["L1: 10 MB x ... non-overlapping"]
  L1 -->|compaction| L2["L2: 10x larger"]
  L2 --> L3["L3 ..."]
  R[read] --> M
  R --> BF{"bloom filter per SSTable"}
  BF -->|maybe| L0
```

### 6.2 Compaction strategies and the three amplifications

* **Write amplification (WA):** bytes written to disk per byte of user data. **Read amplification (RA):**
  files/pages consulted per point read. **Space amplification (SA):** bytes on disk per byte of live data.
  You can improve two at the expense of the third (the RUM conjecture: Read, Update, Memory overheads).

| Strategy | How | WA (approx.) | RA | SA (approx.) | Systems |
|---|---|---|---|---|---|
| Leveled | Each level T x (commonly 10) bigger than the previous, non-overlapping within a level | high: each byte rewritten about T/2 to T times per level, so 10-30 total with T=10 | low: at most one SSTable per level (plus L0) | low: approx. 1 + 1/T = 1.1 | RocksDB/LevelDB default |
| Size-tiered | Merge N similar-size tables into one | low: each byte rewritten about once per tier (approx. 4-8 total) | high: many overlapping tables | high: up to 2x, worst case more during a big merge | Cassandra STCS, RocksDB universal |
| Time-window | Tiered within a time bucket; whole buckets dropped by TTL | low | low for time-bounded reads | low | Cassandra TWCS, time-series |
| FIFO | Drop oldest files | 1 | n/a | n/a | caches, logs |

### 6.3 Bloom filters

A point read for a missing key would otherwise probe every level. Each SSTable carries a **Bloom filter**: a bit
array of `m` bits and `k` hash functions; `insert` sets k bits; `may_contain` answers "definitely not" or
"maybe". There are no false negatives. For `n` keys and target false-positive rate `p`:

`m = -n ln p / (ln 2)^2`,  `k = (m/n) ln 2`,  actual `p ~ (1 - e^(-kn/m))^k`.

Rule of thumb: **10 bits per key gives about 1 % false positives with k = 7**; each additional 4.8 bits per key divides
`p` by 10. Cost: for 100 M keys at 10 bits, 125 MB of RAM. Bloom filters do nothing for range scans, which
must touch every level; that is the LSM's read weakness. Section 17 contains a working implementation.

### 6.4 B-tree versus LSM

| Dimension | B-tree (Postgres, InnoDB) | LSM (RocksDB, Cassandra, LevelDB) |
|---|---|---|
| Write path | random in-place page writes; WAL + FPI | sequential flush; WAL; compaction rewrites later |
| Write throughput | limited by random IO and WAL | typically several times higher on write-heavy loads (workload dependent) |
| Write amplification | approx. 5-50x (page vs row, FPI, indexes) | approx. 5-30x leveled; lower tiered |
| Point read | 1 descent, predictable: approx. 2 uncached IOs | memtable + up to a few SSTables; bloom filters rescue misses; tail latency varies |
| Range scan | excellent (leaf chain) | good within a level, costly across many overlapping tables |
| Latency variance | stable except checkpoints/vacuum | **compaction stalls** and write stalls when L0 backs up |
| Space | fragmentation, bloat (approx. 70-90 % fill) | tiered can double; leveled tight; compresses well (sorted, immutable blocks) |
| Concurrency/transactions | mature MVCC, range locks | tombstones, snapshot via sequence numbers; transactions engine-specific |
| Choose when | OLTP with mixed reads, complex queries, strong consistency | ingest-heavy, time-series, large keyspaces on SSD, write-optimized stores |
| Do NOT choose when | write rate exceeds random-IO budget | many range scans or point-lookups of absent keys without filters; you need ad-hoc SQL |

## 7. Index types and choosing them

| Type | Structure | Supports | Notes |
|---|---|---|---|
| B-tree | B+tree | `= < > BETWEEN`, order, prefix | default; the right answer 90 % of the time |
| Hash | hash buckets | `=` only | WAL-logged and crash-safe since PG 10; rarely beats B-tree |
| GIN | inverted index (key -> posting list/tree of TIDs) | `@>`, `?`, full text `@@`, arrays, jsonb, trigram `LIKE '%x%'` (pg_trgm) | slow to update; `fastupdate` pending list (`gin_pending_list_limit` 4 MB) batches inserts, so reads pay later |
| GiST | balanced tree of bounding predicates | geometry, ranges, nearest-neighbor `<->`, exclusion constraints | lossy; recheck on heap |
| SP-GiST | space-partitioned trees | tries, quad-trees, IP ranges | niche |
| BRIN | min/max summary per block range (default 128 pages) | `= < >` on physically correlated columns | tiny (kilobytes for 20 M rows) but useless if the column is not correlated with heap order |
| Partial | any, with `WHERE` predicate | queries whose predicate implies the index predicate | e.g. `ON orders(user_id) WHERE status = 'pending'` shrinks the index by 10-100x |
| Covering | B-tree with `INCLUDE (cols)` (PG 11+) | index-only scans | included columns are not searchable or ordered, just carried |
| Expression | on `lower(email)`, `(created_at::date)` | exact expression in query | query must use the identical expression |

**Composite index rules.** The index on `(a, b, c)` is sorted by `a`, then `b` within `a`, then `c`. It
serves `a = ?`, `a = ? AND b = ?`, `a = ? AND b > ?`, and `a = ? ORDER BY b` efficiently, but not `b = ?`
alone (Postgres 16 has no skip scan; Postgres 18 added a limited form, so check your version). Order columns:
**equality columns first, then the column used for range or ordering, then INCLUDE columns**; among equality
columns, put the one that serves the most queries first (not necessarily the most selective: index
selectivity matters less than prefix reuse). Redundant indexes (`(a)` when `(a,b)` exists) cost write
amplification for no read benefit.

**Selectivity.** `selectivity = matching rows / total rows`. An index scan costs roughly one random page
read per matching row (worst case, uncorrelated), a seq scan costs a sequential read of the whole table. At
`random_page_cost = 4` (default) the crossover is near 1-5 % of the table; on SSD set it to about 1.1 and the
crossover moves up to 10-20 %. For middle selectivities Postgres uses a **bitmap scan**: collect TIDs from
the index into a bitmap, sort them into heap order, read each heap page once. A boolean column or a 3-value
`plan` column is almost never worth an index alone; a *partial* index on the rare value is.

**Index-only scans** skip the heap when all needed columns are in the index *and* the page is marked
all-visible in the **visibility map** (set by vacuum). On a table that is heavily updated and rarely vacuumed
you will see `Heap Fetches: N` in `EXPLAIN ANALYZE` and no speedup. That is a vacuum-tuning problem
disguised as an indexing problem.

**Every index is a tax:** extra WAL, extra page writes, no HOT updates for changes to indexed columns, vacuum
work, and planner time. Drop unused indexes (`pg_stat_user_indexes.idx_scan = 0` over a full business cycle,
checking replicas too).

## 8. MVCC, vacuum and bloat

### 8.1 Mechanism in Postgres

Multi-version concurrency control lets readers never block writers. Each tuple version carries `xmin` (the
transaction that created it) and `xmax` (the one that deleted or locked it). An `UPDATE` is **delete + insert**:
it sets `xmax` on the old version and inserts a new version elsewhere (possibly another page), chaining
`ctid` forward. A **snapshot** is `(xmin_horizon, xmax_limit, in_progress_xids)`; a version is visible if its
creator committed before the snapshot and its deleter did not. Commit status comes from `pg_xact` (2 bits per
transaction), cached on the tuple as **hint bits** (the first reader after commit may dirty a page just to
set them, so even a `SELECT` can write).

You can see all of it: `SELECT xmin, xmax, ctid, * FROM t;` before and after an update (Lab 6).

### 8.2 Bloat and the xmin horizon

Dead versions occupy space until **vacuum** removes those that no snapshot can still see. The cleanup horizon
is the oldest `xmin` among all running transactions and snapshots; anything older than the horizon can
go. Things that hold the horizon back: a long-running transaction (including one that is `idle in
transaction`), an abandoned **replication slot**, a long query on a standby with `hot_standby_feedback = on`,
and prepared transactions. Check `pg_stat_activity.backend_xmin` and `pg_replication_slots`.
Vacuum frees space for reuse *within* the file; the file only shrinks if trailing pages are entirely empty.
`VACUUM FULL` rewrites the table under `ACCESS EXCLUSIVE` lock (an outage for that table); the online
alternatives are `pg_repack` (extension) or `CREATE INDEX CONCURRENTLY` + swap for indexes.

**Autovacuum** triggers when dead tuples exceed `autovacuum_vacuum_threshold (50) + autovacuum_vacuum_scale_factor
(0.2) x reltuples`. For a 20 M-row table that is **4,000,050 dead tuples**, which is a lot of bloat before it
wakes up. For big hot tables set per-table `autovacuum_vacuum_scale_factor = 0.01` (or lower) and consider
raising `autovacuum_vacuum_cost_limit` (default 200, shared by workers; with the 2 ms `cost_delay` default
in PG 12+, it is deliberately throttled). Vacuum also **freezes** old tuples because transaction ids are 32-bit:
after about 2^31 (approx. 2.1 B) transactions the id space would wrap and old data would appear to be in the
future. `autovacuum_freeze_max_age` (default 200 M) forces an aggressive vacuum well before that; if it is
blocked, Postgres eventually refuses writes. Monitor `age(datfrozenxid)`.

### 8.3 HOT updates

A **heap-only tuple** update avoids touching indexes when (a) no indexed column changed and (b) the new
version fits on the same page. The index entry points at the old version's slot, which now redirects to the
new one. HOT slashes write amplification (no index writes) and allows the page to be pruned opportunistically
without a full vacuum. Practical rules: do not index a frequently updated column unless you need it (an
`updated_at` or `counter` index kills HOT); lower `fillfactor` (e.g., 80-90) on hot-update tables to leave room.
Measure with `pg_stat_user_tables.n_tup_hot_upd / n_tup_upd`.

### 8.4 The alternative: undo-based MVCC

InnoDB updates the row in place and writes the old value to an **undo log**; readers reconstruct old versions
by following undo pointers. Benefits: no heap bloat from updates, secondary-index changes only when indexed
columns change. Costs: a long transaction forces the **purge** to retain undo (history list grows, reads of
old snapshots get slower as they walk long chains), and rollback is as slow as the work done.

| | Version in heap (Postgres) | Undo log (InnoDB, Oracle) |
|---|---|---|
| Update cost | new tuple, maybe new index entries | in-place + undo record |
| Rollback | O(1) | O(work done) |
| Cleanup | vacuum, bloat in table and indexes | purge thread; undo tablespace growth |
| Long reader harm | bloat everywhere | undo growth, slow old-snapshot reads |

## 9. Transactions and ACID, precisely

* **Atomicity:** all changes of a transaction become visible, or none do, including across a crash. Mechanism:
  commit record in WAL plus commit-status bit; uncommitted versions are invisible.
* **Consistency:** the transaction moves the database from one state satisfying declared invariants
  (constraints, FKs, triggers) to another. This is the *application's* property, enforced by the database only
  for invariants you declared. It is unrelated to CAP's "consistency" (linearizability).
* **Isolation:** concurrent transactions behave as if executed in *some* sequential order (at the strongest
  level) or avoid specified anomalies (at weaker levels).
* **Durability:** after `COMMIT` returns, the effects survive crash, within the limits of section 4.4.

Practical rules: transactions are not free (they hold snapshots, locks, and the xmin horizon); keep them
short; never hold one open across a network call to a third party; commit before sending the email, or use
an outbox (see the messaging module).

## 10. Isolation levels and anomalies

### 10.1 The anomalies, with schedules

Notation: `r1(x)` transaction 1 reads x, `w2(x)` transaction 2 writes x, `c` commit.

| Anomaly | Schedule | What went wrong |
|---|---|---|
| Dirty read | `w1(x) r2(x) a1` | T2 read data that never committed |
| Non-repeatable (fuzzy) read | `r1(x) w2(x) c2 r1(x)` | same row, two different values in one transaction |
| Phantom | `r1(WHERE p) w2(insert matching) c2 r1(WHERE p)` | same predicate, different row set |
| Lost update | `r1(x) r2(x) w1(x) c1 w2(x) c2` | T1's write is overwritten using a stale read |
| Read skew | `r1(x) w2(x) w2(y) c2 r1(y)` | T1 sees x before and y after T2: an inconsistent pair (e.g. a sum that does not add up) |
| Write skew | `r1(x,y) r2(x,y) w1(x) w2(y)` | each checks an invariant over a set, writes a *different* row; the invariant is violated though no row was written twice |

### 10.2 The standard versus reality

The SQL standard defines levels by which of dirty read, non-repeatable read and phantom are *permitted*.
The definition is known to be flawed (Berenson et al., "A Critique of ANSI SQL Isolation Levels", 1995):
it omits lost update, read skew and write skew, and it allows implementations that look correct on paper but
are not serializable.

| Level (SQL standard) | Dirty | Non-repeatable | Phantom | **PostgreSQL actual** |
|---|---|---|---|---|
| Read Uncommitted | allowed | allowed | allowed | **Behaves as Read Committed**; dirty reads are impossible |
| Read Committed (default) | no | allowed | allowed | New snapshot per *statement*. Read skew, lost update (read-modify-write in app), write skew possible |
| Repeatable Read | no | no | allowed | **Snapshot Isolation**: one snapshot per transaction; **phantoms do not occur**; lost update prevented (first-updater-wins abort with `40001`); **write skew still possible** |
| Serializable | no | no | no | **SSI**: snapshot isolation plus dependency tracking; aborts with `40001` when a cycle is possible; truly serializable |

Engine comparisons you should be certain of: MySQL/InnoDB's default is Repeatable Read, where plain `SELECT`
uses a snapshot but `UPDATE`/`SELECT ... FOR UPDATE` read the *latest* committed data ("current read") and use
gap/next-key locks; it does not abort on concurrent update, so read-modify-write in application code can lose
updates there. Oracle's "SERIALIZABLE" is snapshot isolation (write skew possible). Always check what a name
actually means in the engine you use, and test it.

### 10.3 Read Committed in Postgres, precisely

Each statement sees a snapshot taken at statement start. For `UPDATE ... WHERE`, if a row matching the
predicate was concurrently updated and committed, the updater waits for the other transaction, then
**re-evaluates the predicate on the newest version** and updates it if it still matches (EvalPlanQual). So
`UPDATE acct SET bal = bal - 10 WHERE id = 1` is safe even at Read Committed. This is not true of
`SELECT bal` followed by `UPDATE ... SET bal = <computed in app>`: that is a lost update. Fix options, from
best to worst: a single atomic statement; `SELECT ... FOR UPDATE`; an optimistic version column; or
`REPEATABLE READ` with retries.

### 10.4 Write skew, and three ways to fix it

On-call rota: invariant "at least one doctor on call". Alice and Bob each run, concurrently:

```sql
BEGIN ISOLATION LEVEL REPEATABLE READ;
SELECT count(*) FROM doctors WHERE on_call;          -- both see 2
UPDATE doctors SET on_call = false WHERE name = $me; -- different rows: no write conflict
COMMIT;                                              -- both commit: zero on call
```

```mermaid
sequenceDiagram
  participant A as T1 (Alice)
  participant DB as Database
  participant B as T2 (Bob)
  A->>DB: BEGIN (snapshot S1)
  B->>DB: BEGIN (snapshot S2)
  A->>DB: count(on_call) = 2
  B->>DB: count(on_call) = 2
  A->>DB: UPDATE alice SET on_call=false
  B->>DB: UPDATE bob SET on_call=false
  A->>DB: COMMIT ok
  B->>DB: COMMIT ok (invariant broken)
```

Fixes: (1) **`SERIALIZABLE`**: the second commit (or one of the statements) fails with SQLSTATE `40001`;
the application retries the whole transaction. (2) **Explicit locking**: `SELECT ... FROM doctors WHERE
on_call FOR UPDATE` locks the rows read, so the second transaction blocks, then (at Read Committed) re-reads.
This works only when the conflicting rows exist; it does **not** protect against inserting a new row that
changes a predicate (a phantom-based write skew, e.g. double-booking a room: no row to lock). (3)
**Materialize the conflict or use a constraint**: lock a dedicated "rota" row, or use a unique /
exclusion constraint (`EXCLUDE USING gist (room WITH =, during WITH &&)`), which is enforced regardless of
isolation level and is the strongest solution when expressible.

### 10.5 Serializable Snapshot Isolation

Snapshot isolation fails only through a specific dependency shape (Fekete et al., 2005): two consecutive
**rw-antidependencies** `T1 --rw--> T2 --rw--> T3` (T1 read something T2 overwrote; T2 read something T3
overwrote) where T3 commits first. Cahill, Rohm and Fekete (2008) turned that into an algorithm; Ports and
Grittner (VLDB 2012) implemented it in PostgreSQL 9.1. Postgres tracks reads with **SIREAD locks**
(predicate locks; they never block anyone, they only record dependencies), at tuple granularity, promoted to
page and then relation granularity when memory limits (`max_pred_locks_per_transaction`) are exceeded.
Consequences:

* **False positives.** SSI aborts when a dangerous structure *might* be a cycle. Sequential scans take
  relation-level SIREAD locks, so unindexed queries cause many spurious aborts. Good indexes make
  serializable cheaper, not just reads.
* **Retry is mandatory.** Wrap each transaction in a loop that retries on `40001` (and `40P01`), with jitter,
  and make the body idempotent apart from its database effects.
* **Overhead** is modest on read-mostly workloads (single-digit to low tens of percent, approx.; measure with
  pgbench custom scripts) and read-only transactions can be declared `READ ONLY DEFERRABLE` to run without it.
* Not all SSI engines are the same: CockroachDB is serializable by default (its own design); do not
  transfer Postgres retry rates to it.

| Strategy | Blocks others? | Prevents | Failure mode | Choose when |
|---|---|---|---|---|
| `SELECT FOR UPDATE` (pessimistic) | yes, waiters queue | lost update, write skew over existing rows | deadlocks, contention on hot rows, lock queue | high contention on few rows |
| Optimistic version column | no | lost update | retry storms under contention | low contention; user-facing edits |
| `REPEATABLE READ` + retry | no | lost update, read skew | write skew remains | read-only reports needing consistency |
| `SERIALIZABLE` + retry | no | all anomalies | spurious aborts, retry loops | complex invariants; you can't enumerate conflicts |
| Constraint / exclusion constraint | only on conflicting insert | the specific invariant | none other than the error | the invariant fits a constraint |

## 11. Locking, queues and deadlocks

**Row locks** (in the tuple header, no lock table entry per row, so locking a million rows is cheap in
memory) come in four strengths: `FOR KEY SHARE` (taken by FK checks), `FOR SHARE`, `FOR NO KEY UPDATE`
(taken by `UPDATE` not changing key columns), `FOR UPDATE`. **Table locks** have eight modes from
`ACCESS SHARE` (any `SELECT`) to `ACCESS EXCLUSIVE` (most `ALTER TABLE`, `DROP`, `VACUUM FULL`, `TRUNCATE`).
`ACCESS EXCLUSIVE` conflicts with everything including `SELECT`.

**The lock queue.** Waiting is first-come-first-served per lock. If transaction A holds `ACCESS SHARE` for 40
minutes and `ALTER TABLE` requests `ACCESS EXCLUSIVE`, the `ALTER` waits for A, and **every later `SELECT` queues behind the `ALTER`**, even
though it would be compatible with A. Mitigations: `SET lock_timeout = '2s'` before DDL and retry; keep transactions
short; kill idle-in-transaction sessions (`idle_in_transaction_session_timeout`); prefer online
operations (`CREATE INDEX CONCURRENTLY`, adding a `NOT VALID` constraint then `VALIDATE`).

**Work queues.** `SELECT ... FOR UPDATE SKIP LOCKED LIMIT n` lets many workers claim disjoint jobs without
blocking each other: the canonical Postgres job-queue idiom (the queue module builds on it). `NOWAIT` fails
immediately instead of waiting. The cost: SKIP LOCKED gives an inconsistent view by design, so use it for
queues, not for business reads.

**Advisory locks** (`pg_advisory_lock(key)`, `pg_try_advisory_xact_lock`) are application-defined mutexes
stored in the lock manager, useful for "only one cron runner" or serializing a per-tenant job. Session-level
ones leak if you forget to release and do not survive transaction-mode pooling; prefer the `xact` variants.

**Deadlocks.** T1 locks row A then wants B; T2 locks B then wants A. Postgres waits `deadlock_timeout` (1 s) before running the
wait-for-graph cycle detector (so a deadlock costs at least 1 s of stall, and the detection is not on the hot
path), then aborts one participant with `40P01`. Prevention: acquire locks in a canonical order (e.g.
`ORDER BY id` in the `SELECT FOR UPDATE`, sort the ids in a batch update), keep transactions short, and
retry. Foreign keys produce hidden deadlocks (the `FOR KEY SHARE` lock on the parent) and a *missing index
on the referencing column* makes `DELETE` on the parent scan the child table while holding locks.

| Concurrency control | Mechanism | Strengths | Weaknesses |
|---|---|---|---|
| Pessimistic | lock before touching | correct under high contention, simple reasoning | blocking, deadlocks, lock queue, held across user think time (never do this) |
| Optimistic | version/CAS check at write | no locks held, scales for low conflict | wasted work and retry storms at high conflict; every writer must follow the protocol |

## 12. Query processing

### 12.1 Pipeline

`Parse` (grammar to parse tree) then `analyze` (resolve names, types) then `rewrite` (views, rules) then
`plan` (choose among alternatives by estimated cost) then `execute` (a tree of iterators pulling rows,
the Volcano model). Prepared statements save parse/analyze; since PG 12 the planner may choose between a
custom plan (using the parameter values) and a cached generic plan, after five executions, on the basis of
cost comparison. A generic plan for a skewed column can be catastrophically wrong (`plan_cache_mode`).

### 12.2 Cost model and statistics

The planner estimates cost in arbitrary units, anchored to `seq_page_cost = 1.0`: `random_page_cost = 4.0`,
`cpu_tuple_cost = 0.01`, `cpu_index_tuple_cost = 0.005`, `cpu_operator_cost = 0.0025`. For a sequential scan:

`cost = relpages x seq_page_cost + reltuples x cpu_tuple_cost + reltuples x (#filter operators) x cpu_operator_cost`

For 220k pages and 20 M tuples with one filter: 220,000 + 200,000 + 50,000 = 470,000. You will reproduce this
number from `pg_class` in a lab, which is the moment the planner stops being magic.

Row estimates come from `ANALYZE`, which samples `300 x default_statistics_target` = 30,000 rows (default
target 100) and stores in `pg_stats`: `null_frac`, `n_distinct`, **most common values** with frequencies, an
equal-frequency **histogram** for the rest, and `correlation` (heap order versus value order, which decides
index-scan cost and BRIN usefulness). Selectivity of `a = x AND b = y` is estimated as the *product*, assuming
independence. When columns are correlated (`country` and `city`), the estimate is far too low, the planner
picks nested loops, and the query takes 1000x longer. Fix with `CREATE STATISTICS ... (dependencies, ndistinct,
mcv)` (PG 10+; MCV in 12+), a higher per-column statistics target, or by rewriting.

Estimates go wrong in predictable places: correlated columns, expressions without expression statistics,
parameters in generic plans, stale stats after bulk load (run `ANALYZE`), joins on skewed keys (estimated as
uniform), and multi-join queries where errors compound multiplicatively.

### 12.3 Scan and join algorithms

| Operator | Cost shape | Best when | Degrades when |
|---|---|---|---|
| Seq scan | `O(pages)` sequential | reading a large fraction; tiny tables | selective filter on a big table |
| Index scan | `O(log N + matches)` random heap reads | selective predicate, or ordering needed with `LIMIT` | many matches, poor correlation |
| Index-only scan | like index scan, no heap | covered columns, page all-visible | visibility map stale |
| Bitmap heap scan | index, then sorted heap pages | medium selectivity, combining several indexes (`BitmapAnd`) | lossy bitmap exceeds `work_mem`, then it rechecks whole pages |
| Nested loop | `O(outer x inner lookup)`; with an index on inner, `O(outer x log M)` | small outer side, indexed inner | large outer, no index: `O(N x M)` |
| Hash join | build hash on the smaller side `O(N)`, probe `O(M)` | large unsorted inputs, equality only | build side exceeds `work_mem`: spills to disk in batches (`Batches > 1`) |
| Merge join | sort both `O(N log N + M log M)` or reuse index order, then one pass | inputs already sorted (e.g. from indexes), very large joins, or when the output must be sorted | sorting a large side |

Join order is the exponential part: `n` tables have `(2n-2)! / (n-1)!` orderings; Postgres uses dynamic
programming up to `join_collapse_limit` (8) tables and a genetic optimizer beyond `geqo_threshold` (12).
Practical impact: a 15-table ORM query can have unstable plans.

### 12.4 Reading EXPLAIN ANALYZE

Always use `EXPLAIN (ANALYZE, BUFFERS)` on the real data (it **executes** the query: wrap `INSERT/UPDATE/DELETE`
in a transaction you roll back). Illustrative plan for
`SELECT * FROM orders WHERE user_id = 42 AND status = 'paid' ORDER BY created_at DESC LIMIT 20;` before any index:

```
Limit  (cost=412873.2..412873.3 rows=20 width=48) (actual time=1893.4..1893.5 rows=20 loops=1)
  ->  Sort  (cost=412873.2..412875.9 rows=1080 width=48) (actual time=1893.4..1893.4 rows=20 loops=1)
        Sort Key: created_at DESC
        Sort Method: top-N heapsort  Memory: 28kB
        ->  Seq Scan on orders  (cost=0.00..412500.0 rows=1080 width=48) (actual time=3.1..1889.0 rows=212 loops=1)
              Filter: ((user_id = 42) AND (status = 'paid'::text))
              Rows Removed by Filter: 19999788
              Buffers: shared hit=1200 read=218800
```

Read it bottom-up: (1) the seq scan read about 219,000 pages and threw away 99.999 % of the rows; (2) estimate
1,080 versus actual 212 is a 5x miss (tolerable); (3) the sort is trivial. The fix is an index that returns
exactly the wanted rows already ordered: `CREATE INDEX ON orders (user_id, status, created_at DESC)`, after
which the plan becomes `Limit -> Index Scan ... (actual time=0.03..0.09 rows=20 loops=1)` with a handful of
buffers. Checklist when reading any plan:

1. Compare `rows=` (estimate) with `actual rows=` at *every* node; the first node where they diverge by 10x or more is the root cause.
2. Multiply `actual time` by `loops` for nodes on the inner side of a nested loop; the displayed time is *per loop*.
3. Large `Rows Removed by Filter` means a missing or unusable index.
4. `Sort Method: external merge Disk: ...` or `Hash ... Batches: 8` mean `work_mem` is too small for that node.
5. `Heap Fetches` high on an index-only scan means vacuum is behind.
6. `Buffers: shared read` is cold IO; repeat the run to see warm numbers, and report both.
7. Planning time versus execution time: a 40 ms plan on a 1 ms query is a prepared-statement problem.
8. `Parallel Seq Scan` with `Workers Launched: 0` means the pool of parallel workers was exhausted.

Use `pg_stat_statements` (enabled in our stack) to find *which* queries matter: sort by `total_exec_time`,
not by `mean_exec_time`. A 2 ms query run 50,000 times per minute outranks a 3 s report run twice a day.

## 13. Partitioning

Declarative partitioning (PG 10+) splits one logical table into child tables by `RANGE` (time, id ranges),
`LIST` (region, tenant) or `HASH` (even spread of a key). Benefits: **partition pruning** (the planner at
plan time, and the executor at run time for parameters, skips partitions whose bounds contradict the
predicate), cheap retention (`DROP TABLE events_2024_01` is instant, versus a `DELETE` of 100 M rows that
generates WAL and bloat), smaller indexes and vacuums that fit in cache, and maintenance in pieces.
Costs and limits: the partition key must be in every primary key and unique constraint (there are no global
indexes); a query without the partition key in its predicate scans every partition; planning time grows with
partition count (hundreds are fine, tens of thousands are not); cross-partition foreign keys to partitioned tables have
restrictions; and it is *not* a performance feature by itself. Partitioning a table whose queries all use the
primary key buys you nothing. Hash partitioning inside one server is for manageability; spreading load across
servers is *sharding*, covered in the scaling module, and it has different failure modes.

## 14. Connections and pooling

Postgres forks a **process per connection** (approx. 5-10 MB baseline RSS each, more with `work_mem` in use
and catalog caches; plus lock-manager and snapshot costs that grow with the connection count).
`max_connections` defaults to 100. Throughput as a function of *active* connections rises until roughly
2-4x the core count (disk-bound workloads tolerate more) and then declines due to context switching, lock
and snapshot contention. Queueing theory says the same: beyond saturation, extra concurrency only adds
queue. So 8,000 client connections should become 30-100 server connections, with the pooler doing the queueing
(and shedding load) outside the database.

| PgBouncer mode | Server connection returned when | Breaks | Choose when |
|---|---|---|---|
| `session` | client disconnects | nothing | few long-lived clients; you need session features |
| `transaction` | transaction ends | session `SET`, session advisory locks, `LISTEN/NOTIFY`, `WITH HOLD` cursors, temp tables; named prepared statements (supported only in pgbouncer 1.21+ with `max_prepared_statements`) | the standard for web apps with many short transactions |
| `statement` | every statement ends | multi-statement transactions entirely | rare, autocommit-only workloads |

Sizing: `default_pool_size` per (db, user) pair (default 20) times pairs must stay below the server's
`max_connections` minus reserved slots. Beware pool-per-app-instance multiplications and the connection
storm after a failover. In transaction mode, a client holding a transaction open (or `idle in transaction`)
pins a server connection, so the timeouts of section 11 become a pooler-capacity concern. A
pooler adds about 0.1-0.3 ms per query hop (approx.) and is itself a SPOF unless replicated.

## 15. Backups, PITR and what "durable" does not cover

* **Logical** (`pg_dump`): portable, slow at scale, consistent snapshot; no point-in-time.
* **Physical** (`pg_basebackup`) plus **continuous WAL archiving** (`archive_mode = on`, `archive_command`):
  restore the base backup, set `recovery_target_time` (or LSN, or a named restore point from
  `pg_create_restore_point`), and Postgres replays archived WAL to that instant: **point-in-time recovery**.
  This is the answer to `DELETE FROM orders;` at 14:03, which a replica cannot help with because the replica
  replicated the mistake faithfully. **A replica is availability, not a backup.**
* **RPO** (data you can lose) equals the archive lag for async archiving (up to `archive_timeout` plus transfer
  time) or zero with a synchronous standby. **RTO** (time to restore) is base-backup size / restore
  throughput plus WAL replay time. A 1 TB base backup at 200 MB/s is approx. 85 minutes before any WAL replays.
* An untested backup is a hypothesis. Schedule restore drills; verify with a row checksum (our
  `sdm util checksum`) and `pg_checksums`/`amcheck` (`bt_index_check`) for corruption.
* Data checksums catch a flipped bit at read time, but cannot repair it.

## 16. Performance pathologies catalog

| Pathology | Symptom | Diagnosis | Fix |
|---|---|---|---|
| N+1 queries | 1 request = 100-1000 queries of 0.3 ms; app latency scales with result size; `pg_stat_statements` shows huge `calls` | per-request query count in logs/tracing | join, `WHERE id = ANY($1)` batching, or a dataloader |
| Missing index | seq scan; `Rows Removed by Filter` in millions | `EXPLAIN`, `pg_stat_user_tables.seq_scan` high with big `seq_tup_read` | index per section 7 |
| Unusable index | index exists, still seq scan | function on column (`lower(col)`), implicit cast (`bigint_col = '5'::numeric`, text vs int), leading wildcard `LIKE '%x'`, `OR` across columns, low selectivity, stale stats | expression index, fix types, trigram GIN, `UNION`, `ANALYZE` |
| Unused/duplicate indexes | slow writes, large disk | `idx_scan = 0` | drop (after verifying on replicas) |
| OFFSET pagination | page 10,000 slow, latency linear in offset, duplicates or gaps under writes | `OFFSET 200000 LIMIT 20` reads and discards 200,000 rows | **keyset**: `WHERE (created_at, id) < ($1, $2) ORDER BY created_at DESC, id DESC LIMIT 20` with a matching composite index; constant time per page |
| `COUNT(*)` on big tables | seconds per call | MVCC means counts need visibility checks: no stored row count | approximate counts (`reltuples`), counter tables, index-only scan with fresh visibility map |
| `NOT IN (subquery)` with NULLs | wrong results or hash-less plans | NULL semantics | `NOT EXISTS` |
| Long transactions | bloat, lock queue, replica conflicts | `pg_stat_activity` where `xact_start` is old | timeouts, split work, batch with commits |
| Lock queue | all queries on a table hang | `pg_locks` joined to `pg_stat_activity` (`pg_blocking_pids()`) | section 11 |
| Hot row | throughput flat while CPU idle; many waiters on one `UPDATE counters SET n = n + 1` | wait events `Lock:transactionid` / `tuple` | shard the counter across N rows, batch, or move to Redis and flush |
| Unbounded `IN` lists / giant batch inserts | planner time, memory | | chunk of 500-5,000; use `COPY` for bulk loading (10-50x faster than single inserts, approx.) |
| Connection storm | `too many clients`, CPU in context switching | `pg_stat_activity` count | pooler, section 14 |
| Checkpoint stalls | periodic latency spikes every 5 min | `pg_stat_bgwriter`/`checkpointer` logs with `log_checkpoints` | larger `max_wal_size`, tune `checkpoint_completion_target` |
| Generic plan regression | same prepared query suddenly slow after the 6th execution | `plan_cache_mode = force_custom_plan` test | per-query custom plans or rewrite |

**The golden diagnostic order** for a slow system: (1) is it the database at all (app, network, pool)? (2) top
queries by total time; (3) waiting or working (`pg_stat_activity.wait_event_type`: `Lock`, `IO`, `LWLock`,
`Client`); (4) plan of the worst query with `BUFFERS`; (5) change one thing, re-measure on the same data.

## 17. Rust examples

All four snippets are std-only, edition 2024, and were compiled and run with `rustc --edition 2024`.
They are mechanism sketches, not production code. Note that `gen` is a reserved keyword in edition 2024
(do not use it as an identifier; the toolbox command `sdm gen` is unaffected).

### 17.1 A toy WAL: append with checksum and fdatasync, replay stops at a torn tail

```rust
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;

/// CRC-32 (IEEE, reflected), bitwise: slow but dependency-free.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Record layout: [len: u32 LE][crc32(payload): u32 LE][payload]
struct Wal {
    file: File,
}

impl Wal {
    fn open(path: &Path) -> io::Result<Wal> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Wal { file })
    }

    /// Append one record; returns only after fdatasync, i.e. durable.
    fn append(&mut self, payload: &[u8]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(8 + payload.len());
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(&crc32(payload).to_le_bytes());
        buf.extend_from_slice(payload);
        self.file.write_all(&buf)?; // one write call: fewer torn-write shapes
        self.file.sync_data() // fdatasync: the commit point
    }
}

/// Replay valid records; stop at the first torn or corrupt one.
/// Returns the records and the byte offset of the valid prefix.
fn replay(path: &Path) -> io::Result<(Vec<Vec<u8>>, u64)> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    let (mut pos, mut out) = (0usize, Vec::new());
    while pos + 8 <= bytes.len() {
        let len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let crc = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap());
        let end = pos + 8 + len;
        if end > bytes.len() || crc32(&bytes[pos + 8..end]) != crc {
            break; // torn tail: everything after is discarded
        }
        out.push(bytes[pos + 8..end].to_vec());
        pos = end;
    }
    Ok((out, pos as u64))
}

fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join("toy.wal");
    let _ = std::fs::remove_file(&path);
    let mut wal = Wal::open(&path)?;
    wal.append(b"SET a=1")?;
    wal.append(b"SET b=2")?;
    // simulate a torn write: half of a third record
    OpenOptions::new().append(true).open(&path)?.write_all(&[9, 0, 0, 0, 1, 2])?;
    let (recs, valid) = replay(&path)?;
    assert_eq!(recs.len(), 2);
    // recovery truncates the garbage so new appends follow valid data
    OpenOptions::new().write(true).open(&path)?.set_len(valid)?;
    println!("recovered {} records, valid prefix {} bytes", recs.len(), valid);
    Ok(())
}
```

What to notice: the commit point is `sync_data()`, not `write_all`. A record is accepted only if its length
fits and its CRC matches, so a crash mid-append is indistinguishable from "the transaction never
happened", which is exactly atomicity. After recovery we truncate to the valid prefix, otherwise new
appends would sit behind garbage and be unreadable on the next replay. Missing for production: a
directory fsync on creation, log segments and rotation, group commit, and LSNs. Your project part 2 adds them.

### 17.2 A minimal B+tree: search, insert, split

```rust
const MAX_KEYS: usize = 4; // real engines: hundreds, sized by page bytes

enum Node {
    Leaf { keys: Vec<u64>, vals: Vec<String> },
    Inner { keys: Vec<u64>, kids: Vec<Node> }, // kids.len() == keys.len() + 1
}

impl Node {
    fn search(&self, k: u64) -> Option<&str> {
        match self {
            Node::Leaf { keys, vals } => keys.binary_search(&k).ok().map(|i| vals[i].as_str()),
            Node::Inner { keys, kids } => {
                // child i holds keys in [keys[i-1], keys[i])
                let i = keys.partition_point(|&s| s <= k);
                kids[i].search(k)
            }
        }
    }

    /// Insert; if this node splits, return (separator, new right sibling).
    fn insert(&mut self, k: u64, v: String) -> Option<(u64, Node)> {
        match self {
            Node::Leaf { keys, vals } => {
                match keys.binary_search(&k) {
                    Ok(i) => { vals[i] = v; return None; }
                    Err(i) => { keys.insert(i, k); vals.insert(i, v); }
                }
                if keys.len() <= MAX_KEYS { return None; }
                let mid = keys.len() / 2;
                let (rk, rv) = (keys.split_off(mid), vals.split_off(mid));
                Some((rk[0], Node::Leaf { keys: rk, vals: rv })) // separator is copied up
            }
            Node::Inner { keys, kids } => {
                let i = keys.partition_point(|&s| s <= k);
                let (sep, right) = kids[i].insert(k, v)?;
                keys.insert(i, sep);
                kids.insert(i + 1, right);
                if keys.len() <= MAX_KEYS { return None; }
                let mid = keys.len() / 2;
                let mut rkeys = keys.split_off(mid);
                let up = rkeys.remove(0); // separator is moved up, not copied
                let rkids = kids.split_off(mid + 1);
                Some((up, Node::Inner { keys: rkeys, kids: rkids }))
            }
        }
    }

    fn depth(&self) -> usize {
        match self {
            Node::Leaf { .. } => 1,
            Node::Inner { kids, .. } => 1 + kids[0].depth(),
        }
    }
}

struct BTree { root: Node }

impl BTree {
    fn new() -> Self { BTree { root: Node::Leaf { keys: vec![], vals: vec![] } } }
    fn get(&self, k: u64) -> Option<&str> { self.root.search(k) }
    fn put(&mut self, k: u64, v: String) {
        if let Some((sep, right)) = self.root.insert(k, v) {
            // root split: the only way a B-tree grows taller
            let old = std::mem::replace(&mut self.root, Node::Leaf { keys: vec![], vals: vec![] });
            self.root = Node::Inner { keys: vec![sep], kids: vec![old, right] };
        }
    }
}

fn main() {
    let mut t = BTree::new();
    for k in 0..1000u64 { t.put((k * 7919) % 1000, format!("v{k}")); }
    assert_eq!(t.get(0), Some("v0"));
    assert!(t.get(1000).is_none());
    println!("depth for 1000 keys at fanout<=5: {}", t.root.depth());
}
```

Notice that leaf splits *copy* the separator up while internal splits *move* it up, that only a root split
increases height, and that `MAX_KEYS = 4` produces depth 6 for 1,000 sequential-ish keys whereas fanout 365
(section 5.1) needs 3. Missing: deletion and merge, variable-size keys, on-disk pages, sibling links, and
concurrency (latch coupling or Lehman-Yao high keys).

### 17.3 A Bloom filter sized by the formulas in section 6.3

```rust
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

struct Bloom { bits: Vec<u64>, m: usize, k: u32 }

impl Bloom {
    /// n expected items, target false-positive rate p.
    /// m = -n ln p / (ln 2)^2 ; k = (m/n) ln 2
    fn new(n: usize, p: f64) -> Bloom {
        let ln2 = std::f64::consts::LN_2;
        let m = (-(n as f64) * p.ln() / (ln2 * ln2)).ceil() as usize;
        let k = ((m as f64 / n as f64) * ln2).round().max(1.0) as u32;
        Bloom { bits: vec![0; m.div_ceil(64)], m, k }
    }
    fn h<T: Hash>(item: &T) -> (u64, u64) {
        let mut a = DefaultHasher::new();
        item.hash(&mut a);
        let h1 = a.finish();
        let mut b = DefaultHasher::new();
        (h1, 0xdead_beef_u64).hash(&mut b);
        (h1, b.finish() | 1) // odd step
    }
    fn insert<T: Hash>(&mut self, item: &T) {
        let (h1, h2) = Self::h(item);
        for i in 0..self.k as u64 {
            let bit = (h1.wrapping_add(i.wrapping_mul(h2)) % self.m as u64) as usize;
            self.bits[bit / 64] |= 1 << (bit % 64);
        }
    }
    fn may_contain<T: Hash>(&self, item: &T) -> bool {
        let (h1, h2) = Self::h(item);
        (0..self.k as u64).all(|i| {
            let bit = (h1.wrapping_add(i.wrapping_mul(h2)) % self.m as u64) as usize;
            self.bits[bit / 64] & (1 << (bit % 64)) != 0
        })
    }
}

fn main() {
    let n = 100_000;
    let mut b = Bloom::new(n, 0.01);
    for i in 0..n as u64 { b.insert(&i); }
    assert!((0..n as u64).all(|i| b.may_contain(&i))); // no false negatives, ever
    let fp = (n as u64..n as u64 + 100_000).filter(|i| b.may_contain(i)).count();
    println!("m={} bits ({:.1} bits/key), k={}, measured FP rate {:.3}%",
        b.m, b.m as f64 / n as f64, b.k, fp as f64 / 1000.0);
}
```

Expected output: about 9.6 bits per key, `k = 7`, measured false-positive rate near 1 %. Change `p` to `0.001`
and observe about 14.4 bits per key and `k = 10`.

### 17.4 A tiny LSM: memtable, flush to an immutable sorted run, tombstones, newest-wins reads

```rust
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

/// None = tombstone. A delete is a write, not an erase.
type Mem = BTreeMap<String, Option<String>>;

struct Lsm {
    dir: PathBuf,
    mem: Mem,
    mem_bytes: usize,
    limit: usize,
    tables: Vec<PathBuf>, // oldest first
}

impl Lsm {
    fn new(dir: &Path, limit: usize) -> io::Result<Lsm> {
        fs::create_dir_all(dir)?;
        Ok(Lsm { dir: dir.into(), mem: Mem::new(), mem_bytes: 0, limit, tables: vec![] })
    }

    fn put(&mut self, k: &str, v: Option<&str>) -> io::Result<()> {
        // a real engine appends to a WAL here first
        self.mem_bytes += k.len() + v.map_or(0, str::len);
        self.mem.insert(k.into(), v.map(Into::into));
        if self.mem_bytes >= self.limit { self.flush()?; }
        Ok(())
    }

    /// Write the memtable as a sorted, immutable run: one sequential write.
    fn flush(&mut self) -> io::Result<()> {
        let path = self.dir.join(format!("sst-{:06}.txt", self.tables.len()));
        let tmp = path.with_extension("tmp");
        let mut w = BufWriter::new(fs::File::create(&tmp)?);
        for (k, v) in &self.mem {
            match v {
                Some(v) => writeln!(w, "{k}\tP\t{v}")?,
                None => writeln!(w, "{k}\tD\t")?,
            }
        }
        w.into_inner()?.sync_all()?;
        fs::rename(&tmp, &path)?; // atomic publish
        self.tables.push(path);
        self.mem.clear();
        self.mem_bytes = 0;
        Ok(())
    }

    /// Newest data wins: memtable, then tables newest to oldest.
    fn get(&self, k: &str) -> io::Result<Option<String>> {
        if let Some(v) = self.mem.get(k) { return Ok(v.clone()); }
        for t in self.tables.iter().rev() {
            for line in io::BufReader::new(fs::File::open(t)?).lines() {
                let line = line?;
                let mut it = line.splitn(3, '\t');
                if it.next() == Some(k) {
                    return Ok(match it.next() {
                        Some("P") => it.next().map(String::from),
                        _ => None, // tombstone hides older versions
                    });
                }
            }
        }
        Ok(None)
    }
}

fn main() -> io::Result<()> {
    let dir = std::env::temp_dir().join("toy-lsm");
    let _ = fs::remove_dir_all(&dir);
    let mut db = Lsm::new(&dir, 64)?;
    for i in 0..20 { db.put(&format!("k{i:02}"), Some(&format!("v{i}")))?; }
    db.put("k03", None)?; // delete
    db.put("k05", Some("new"))?; // overwrite
    assert_eq!(db.get("k03")?, None);
    assert_eq!(db.get("k05")?.as_deref(), Some("new"));
    assert_eq!(db.get("k07")?.as_deref(), Some("v7"));
    println!("{} sstables on disk", db.tables.len());
    Ok(())
}
```

Missing: WAL for the memtable, an index and Bloom filter per table, binary search within tables (we scan
linearly), and, above all, compaction. Write the compaction in your project: merge runs newest-wins and drop
tombstones only when merging into the oldest run (dropping earlier resurrects older versions).

## 18. Real-world references (all exist)

* PostgreSQL documentation: chapters on Concurrency Control (MVCC and isolation levels), Write-Ahead Logging,
  Routine Vacuuming, Using EXPLAIN, Planner statistics, Backup and Restore (continuous archiving and PITR),
  and the `pg_stat_*` views.
* The Postgres source tree README files for the B-tree (`src/backend/access/nbtree/README`) and for SSI
  (`src/backend/storage/lmgr/README-SSI`).
* Mohan et al., "ARIES: A Transaction Recovery Method Supporting Fine-Granularity Locking and Partial
  Rollbacks Using Write-Ahead Logging" (ACM TODS, 1992).
* Berenson et al., "A Critique of ANSI SQL Isolation Levels" (SIGMOD 1995).
* Cahill, Rohm, Fekete, "Serializable Isolation for Snapshot Databases" (SIGMOD 2008); Ports and Grittner,
  "Serializable Snapshot Isolation in PostgreSQL" (VLDB 2012).
* O'Neil et al., "The Log-Structured Merge-Tree (LSM-Tree)" (Acta Informatica, 1996); Chang et al.,
  "Bigtable" (OSDI 2006); the RocksDB wiki on compaction and tuning.
* Lehman and Yao, "Efficient Locking for Concurrent Operations on B-Trees" (ACM TODS, 1981).
* Selinger et al., "Access Path Selection in a Relational Database Management System" (SIGMOD 1979): the
  origin of cost-based optimization.
* Bloom, "Space/Time Trade-offs in Hash Coding with Allowable Errors" (CACM, 1970).
* Pillai et al., "All File Systems Are Not Created Equal: On the Complexity of Crafting Crash-Consistent
  Applications" (OSDI 2014): why the directory fsync matters.

## 19. Lab map (contract with labs.md)

The labs use the Postgres stack (`postgres.yml`, plus `postgres-replica.yml` for pgbouncer on port 6432),
load 20 M rows from `sdm gen` (`users`, `orders`, `order-items`; always with explicit `--seed`), and run two
`psql` sessions side by side (two terminals) wherever concurrency matters. `labs.md` follows this order.

| Lab | Topic | Core measurement |
|---|---|---|
| 1 | Load 20 M rows (`COPY` versus batched `INSERT`), page and tuple anatomy (`pageinspect`, `pg_relation_size`) | rows/s, bytes per row vs your estimate |
| 2 | Buffer pool: cold vs warm, `pg_buffercache`, scan ring buffer | `shared hit` vs `read`, latency ratio |
| 3 | Crash recovery: `kill -9` the container mid-write, restart, verify with `sdm util checksum` and `pg_stat_*`; read the recovery log | acknowledged rows lost = 0; recovery time vs WAL size |
| 4 | Durability knobs: `synchronous_commit`, `fsync`, `wal_sync_method`, `commit_delay` with `pgbench` | TPS and commit latency per setting; loss in the `off` case |
| 5 | Index experiments: B-tree sizes and timings, sequential vs random key (UUIDv4 vs time-ordered), fillfactor, partial and covering, BRIN | index bytes, insert rate, lookup p50/p99 |
| 6 | MVCC and bloat: `xmin/xmax`, update storms, HOT ratio, held-back horizon, vacuum effect | table size over time, dead tuples, `n_tup_hot_upd` |
| 7 | Every anomaly with two sessions at each isolation level; write skew and its three fixes | matrix of observed vs standard |
| 8 | Locks: lock queue behind `ALTER`, `SKIP LOCKED` queue, deadlock reproduction and ordered fix | blocked time, `pg_locks` |
| 9 | `EXPLAIN ANALYZE` tuning on 20 M rows: estimate errors, correlated-column statistics, join algorithm forcing | before/after plans and ms |
| 10 | `pgbench` with and without pgbouncer at 50, 200, 1,000 clients; OFFSET vs keyset | TPS curve, latency vs connections |
| 11 | Partitioning and PITR: range-partition `events`, pruning, drop-partition retention, base backup and restore to a timestamp | rows recovered, restore time |

## 20. Day-by-day plan (7 days, 1.5-3 h per day)

| Day | Read (README) | Do | Output |
|---|---|---|---|
| 1 | Sections 1-4 | `labs.md` Labs 1-2; start the Part 2 KV-store design | table of estimated vs measured sizes; `shared hit/read` ratios |
| 2 | Section 4.4 and 5-6 | Lab 3 and Lab 4; `drills.md` storage and WAL drills; build Part 2 KV store with WAL | crash-recovery log annotated; TPS per durability level |
| 3 | Section 7 | Lab 5; `drills.md` index and depth-math drills | index size/timing table; written rule for column order |
| 4 | Section 8 | Lab 6; extend KV store with compaction or snapshot | bloat graph, HOT ratio, vacuum before/after |
| 5 | Sections 9-11 | Labs 7-8; `drills.md` anomaly-schedule drills | anomaly matrix; write-skew fix verified |
| 6 | Sections 12-16 | Labs 9-10 and 11; start `project.md` Part 1 baseline measurements | before-plans for the 10 workload queries; pgbench curves |
| 7 | Review of everything | Finish `project.md` Part 1 fixes and postmortem; Part 2 `kill -9` test suite; `review.md` self-check and interview prompts | design doc and postmortem; pass/fail of recovery tests |

Allow 2-3 extra days if you do the stretch goals. If you are short on time, never skip Labs 3, 7 and 9: they
are the three that change how you work.

## 21. The project, in brief (details in `project.md`)

**Part 1: Slow query clinic.** You receive a workload spec: a 20 M-row dataset loaded from `sdm gen` with fixed
seeds, and ten problems (six slow queries, four hot or contended transactions, each with a latency
budget such as "p99 under 20 ms at 200 qps"). You diagnose each with evidence (plan, `pg_stat_statements`,
`pg_locks`), fix it (index, rewrite, statistics, isolation or locking change, pooling, vacuum settings,
partitioning), prove it with before/after numbers under the same load, and write a postmortem including
what you tried that did *not* work and the write-side cost of each added index. Pass criteria: all budgets
met, and total insert throughput within a stated percentage of baseline.

**Part 2: a tiny key-value store with a WAL.** Specified as a CLI or TCP/HTTP interface (`PUT`, `GET`, `DEL`,
snapshot), language-agnostic. Required: write-ahead log with per-record checksum, fsync on commit,
crash recovery on startup that tolerates a torn tail, compaction or snapshotting, and a `kill -9` test
harness that runs random workloads, kills the process at random points, restarts and asserts that every
acknowledged write survives and no unacknowledged corruption appears.

## 22. Anti-patterns and interview traps

* "Add an index" as the first and last answer. Ask what it costs on writes and whether the planner will use it.
* Using `REPEATABLE READ` and believing it is serializable. (In Postgres it permits write skew.)
* Treating `synchronous_commit = off` and `fsync = off` as the same thing. One loses a bounded window, the other can destroy the cluster.
* "Replicas are our backup."
* Holding transactions open across HTTP calls, user input or queues.
* Retrying on `40001`/`40P01` without a loop (or without idempotence), or retrying forever without jitter.
* Random UUIDv4 primary keys on a billion-row, insert-heavy table, with no discussion of locality.
* Quoting "B-trees are O(log N)" without the fanout and cache analysis; quoting "LSM is faster for writes"
  without naming the compaction debt and stalls.
* `SELECT *` across a covering index (kills index-only scans), `OFFSET` for deep pagination, `COUNT(*)` in a hot path.
* Raising `max_connections` to fix connection errors instead of pooling.
* Increasing `work_mem` globally: it is **per sort/hash node per connection**, so 1,000 connections x 3 nodes x 64 MB can OOM the host.
* Tuning on a tiny dataset: plans at 10,000 rows say nothing about 20 M.
* Cargo-culting settings: "set `random_page_cost = 1.1`" is right for SSD, wrong for an HDD, and irrelevant if the
  problem is a lock.

Interview prompts to practice aloud: "walk me through what happens between `COMMIT` and the client seeing OK,
and what survives power loss at each step"; "two users book the last seat: show me three ways to prevent it and their
failure modes"; "this query got 100x slower last night with no deploy: your first five steps".

## 23. Further reading

* Martin Kleppmann, *Designing Data-Intensive Applications* (O'Reilly, 2017): chapters 3 (storage and
  retrieval), 7 (transactions).
* Alex Petrov, *Database Internals* (O'Reilly, 2019): B-trees, LSM, transaction processing and recovery.
* Hellerstein, Stonebraker, Hamilton, "Architecture of a Database System" (Foundations and Trends in
  Databases, 2007).
* Bruce Momjian's "Inside PostgreSQL" talks and Hironobu Suzuki's *The Internals of PostgreSQL* (free online).
* Markus Winand, *SQL Performance Explained* (also at use-the-index-luke.com): indexing for developers.
* Gregory Smith, *PostgreSQL 9.0 High Performance* (dated but still instructive on I/O, checkpoints, and measurement methodology).
* Google, *Site Reliability Engineering* (2016): for the operational framing of RPO, RTO and postmortems used in the project.
