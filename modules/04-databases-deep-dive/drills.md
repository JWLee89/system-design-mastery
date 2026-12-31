# Module 04 drills: estimate, trace, read, decide

Eighteen short drills, 5 to 20 minutes each. They are paper-and-calculator exercises: you do the arithmetic, trace the interleaving, or read the plan, then open the answer. Do each one before looking. The point is speed and accuracy at the numbers that decide designs: tree height, write amplification, WAL volume, hit ratios, which transaction survives, which index to build, how many connections you really need.

Conventions: 1 page is 8,192 bytes with 8,168 usable for tuples (README 3.1); a B-tree page has 8,100 usable bytes and leaf fill of 90 percent (README 5.1); KB, MB, GB are decimal (1 GB = 10^9 bytes) unless GiB is written. Every number was computed twice. Isolation outcomes and the deadlock victim were verified on `postgres:16` with the two-session traces shown; B-tree sizes were verified by building indexes on 1,000,000 rows; the plans in drills 11 and 12 are real output from tables of about 200,000 rows. Statements that are arithmetic on stated assumptions say so.

| # | Topic | Skill |
|---|---|---|
| 1 | B-tree height and fanout | Estimate pages, levels and cached levels for a key type |
| 2 | LSM write, read and space amplification | Compare leveled and size-tiered compaction numerically |
| 3 | Bloom filters in an LSM | Size a filter and compute wasted reads |
| 4 | WAL volume and full-page images | Predict WAL per checkpoint interval |
| 5 | Buffer pool hit math | Hit ratio, average access time, what a bigger cache buys |
| 6 | Group commit | Commit throughput from fsync latency |
| 7 | Lost update across isolation levels | Trace RC, RR, SERIALIZABLE |
| 8 | Non-repeatable read and phantom | Trace RC, RR, SERIALIZABLE |
| 9 | Write skew | Trace and fix |
| 10 | Predicate re-check under READ COMMITTED | The one place RC is smarter than it looks |
| 11 | Reading EXPLAIN and choosing an index | From a plan to a composite index |
| 12 | Estimate versus actual | Find the first node that lies |
| 13 | Composite index design for four queries | Minimal set of indexes |
| 14 | Nested loop versus hash join | Find the crossover |
| 15 | Deadlock cycle detection | Wait-for graph and victim |
| 16 | Bloat and autovacuum arithmetic | Thresholds, intervals, steady-state size |
| 17 | MVCC visibility | Apply a snapshot to tuple headers |
| 18 | Pool sizing | Little's law and the cost of too small and too large |

To reproduce the isolation traces, start a throwaway server (`docker run -d --name drillpg -e POSTGRES_PASSWORD=x postgres:16`), open two `psql` sessions (`docker exec -it drillpg psql -U postgres`), run the steps in the order and with the timings shown, and remove it afterwards (`docker rm -f drillpg`).

---

## Drill 1: B-tree height and fanout

A table has 500 million rows. Compare two primary-key choices: a `bigint` and a 36-character text UUID. Use 8,100 usable bytes per index page and 90 percent fill. An index entry is the 8-byte index tuple header, the key (for text: a 1-byte varlena header plus 36 bytes, so 45 bytes, padded to 48), and a 4-byte line pointer.

1. Entry size and fanout for each key type.
2. Number of pages at each level and the height, for each.
3. Size of the leaf level in GB.
4. Which levels fit in 256 MB of cache, and how many uncached page reads does a point lookup cost?

<details><summary>Answer</summary>

1. `bigint`: 8 + 8 + 4 = 20 bytes; fanout = 8,100 x 0.9 / 20 = 7,290 / 20 = 364.5, call it 365. Text: 8 + 48 + 4 = 52 bytes; fanout = 7,290 / 52 = 140.2, call it 140.
2. `bigint`: leaves = 500,000,000 / 365 = 1,369,864 pages; next level = ceil(1,369,864 / 365) = 3,754; next = ceil(3,754 / 365) = 11; next = 1 (the root). Four levels: 1,369,864 / 3,754 / 11 / 1. Text: leaves = 500,000,000 / 140 = 3,571,429; then 25,511; then 183; then 2; then 1. Five levels.
3. `bigint` leaves: 1,369,864 x 8,192 B = 11.2 GB. Text leaves: 3,571,429 x 8,192 B = 29.3 GB. The text key makes the index 2.6 times larger, and the extra level costs one more page per lookup if not cached.
4. Everything above the leaves: `bigint` 3,754 + 11 + 1 = 3,766 pages = 30.9 MB; text 25,511 + 183 + 2 + 1 = 25,697 pages = 210.5 MB. Both fit in 256 MB (the text one leaves little room for anything else). A lookup then costs one leaf read plus one heap read: 2 uncached random reads, whichever key type you choose. Height 4 versus 5 does not change that; the cache hides it. The real cost of the wide key is the 18 GB of extra index that competes with data for cache and that every insert has to maintain.

Cross-check (measured, `postgres:16`, 1,000,000 rows, index built after loading): the `bigint` index has 2,733 leaf pages (predicted 1,000,000 / 365 = 2,740) and 11 internal pages, tree level 2; the 36-character text index has 7,143 leaf pages (predicted 1,000,000 / 140 = 7,143) and 66 internal pages. Leaf density was 90 percent in both. Inserting keys in random order (random UUIDs into a live index) instead of building after load leaves pages 60 to 75 percent full, so expect 20 to 40 percent more pages than these figures.

</details>

## Drill 2: LSM write, read and space amplification

An LSM store holds 100 GB of live data. Memtable 64 MB, L1 target 256 MB, size ratio T = 10 for leveled compaction. Clients write 5,000 puts per second of 1 KB each (5 MB/s of user data). Compare with size-tiered compaction that merges 4 similar-sized runs into one.

1. How many levels does leveled compaction need? How many tiers does size-tiered need?
2. Give a write-amplification range for each, and the disk write bandwidth each implies.
3. Worst-case number of sorted runs a point lookup must consult for a key that is absent (no Bloom filters).
4. Space amplification for each (README 6.2).

<details><summary>Answer</summary>

1. Leveled capacities: L1 = 256 MB, L2 = 2.56 GB, L3 = 25.6 GB, L4 = 256 GB. 100 GB does not fit in L3 (0.256 + 2.56 + 25.6 = 28.4 GB), so data reaches L4: four levels plus L0 (the flush target). Size-tiered: tier sizes 64 MB x 4^k; 100 GB / 64 MB = 1,563 memtable-sized units, and log base 4 of 1,563 = 5.3, so six tiers (runs of 64 MB, 256 MB, 1 GB, 4 GB, 16 GB, 64 GB).
2. Every byte is written to the WAL (1) and flushed from the memtable (1). Leveled: moving a byte into the next level rewrites it between T/2 and T times (README 6.2), so WA is 2 + 4 x 5 = 22 to 2 + 4 x 10 = 42 by arithmetic; deployed systems report 10 to 30, because the large last level is merged into less often than the bound assumes. At 5 MB/s of user writes that is 110 to 210 MB/s of disk writes by the arithmetic, a big share of a SATA SSD (the sustained write rate is a design input). Size-tiered: each byte is merged once per tier, so WA is about 1 (WAL) + 6 tiers = 7, giving 35 MB/s.
3. Leveled: up to 4 L0 files (the usual trigger) plus one run per level for 4 levels = 8 runs. Size-tiered: up to 4 runs in each of 6 tiers = 24. Each run is a Bloom-filter check plus, on a false positive, an index and a data block read.
4. Leveled: 1 + 1/T = 1.1, so about 110 GB on disk. Size-tiered: up to 2x, so up to 200 GB, and more transiently while a big merge holds both inputs and output. The trade: leveled spends 3x the write bandwidth to get 3x fewer runs per read and about half the disk. That is the RUM conjecture in numbers. The right choice depends on which resource your workload exhausts first (write bandwidth, read latency, or disk).

</details>

## Drill 3: Bloom filters in an LSM

Use the stores of Drill 2 (leveled, 8 runs in the worst case; size-tiered, 24 runs). Each run has a Bloom filter with 10 bits per key and k = 7 hash functions. The store has 100 million keys in total.

1. False-positive rate of one filter. (Use p = (1 - e^(-k n / m))^k.)
2. Expected wasted run reads for a lookup of an absent key, leveled and tiered.
3. Memory for all filters.
4. How many bits per key for a 0.1 percent false-positive rate?

<details><summary>Answer</summary>

1. k n / m = 7 / 10 = 0.7; e^(-0.7) = 0.4966; 1 - 0.4966 = 0.5034; 0.5034^7 = 0.00819. About 0.82 percent. (With the optimal k = (m/n) ln 2 = 6.93 the result is the same to two digits.)
2. Leveled: 8 x 0.00819 = 0.066 wasted reads per absent-key lookup, against 8 without filters. Tiered: 24 x 0.00819 = 0.197, against 24. The filters turn the read-amplification gap (8 versus 24) into 0.07 versus 0.20 extra reads: small enough that read amplification stops being the deciding factor, which is why tiered or universal compaction plus Bloom filters is popular for write-heavy loads. A present key costs one real read plus the false positives from the newer runs it passed.
3. 100,000,000 keys x 10 bits = 10^9 bits = 125 MB (all filters together, whichever compaction). Filters are per key, not per run.
4. m/n = -ln(0.001) / (ln 2)^2 = 6.908 / 0.4805 = 14.4 bits per key (and k = 10). Going from 1 percent (9.6 bits) to 0.1 percent costs 50 percent more memory for 10x fewer wasted reads. Range scans do not benefit from point-key Bloom filters.

</details>

## Drill 4: WAL volume and full-page images

A table has 10 million pages (82 GB). An OLTP workload runs 5,000 single-row updates per second, spread uniformly at random over all pages. A WAL record for one such update is about 120 bytes (assume). `full_page_writes = on`; `checkpoint_timeout` is 5 minutes.

1. WAL generated per second if every touched page had already logged its full-page image since the last checkpoint.
2. Expected number of distinct pages touched in one 5-minute interval, and how many full-page images (FPIs) that makes.
3. WAL generated per 5-minute interval and per second on average.
4. You double `checkpoint_timeout` to 10 minutes. New average WAL rate? Why is the gain small, and when would it be large?
5. `max_wal_size` at its 1 GB default: what happens, and what should you set?

<details><summary>Answer</summary>

1. 5,000 x 120 B = 0.6 MB/s. That is the steady-state cost of a page that is already dirty since the checkpoint.
2. Updates per interval: 5,000 x 300 = 1,500,000. Distinct pages touched with N = 10^7 pages and n = 1.5 x 10^6 random touches: N (1 - e^(-n/N)) = 10^7 x (1 - e^(-0.15)) = 10^7 x 0.1393 = 1,392,920 pages. Each of those pages logs one 8 KB full-page image on its first modification after the checkpoint (torn-page protection). That is 93 percent of all updates (1,392,920 / 1,500,000).
3. FPIs: 1,392,920 x 8,192 = 11.41 GB. Records: 1.5 M x 120 B = 0.18 GB. Total 11.59 GB per interval, 38.6 MB/s on average, 64 times the 0.6 MB/s of item 1. (Compression with `wal_compression` shrinks FPIs by a factor that depends on the data; it is not applied here.)
4. 10-minute interval: 3,000,000 updates; distinct pages = 10^7 x (1 - e^(-0.3)) = 2,591,818; FPIs = 21.23 GB; records 0.36 GB; total 21.59 GB per 600 s = 36.0 MB/s. Only 7 percent lower, because the table is so large that almost every update still touches a fresh page. If the hot set were 100,000 pages (0.8 GB), the same formula gives 3.3 MB/s at 5 minutes and 2.0 MB/s at 10 minutes: a long interval helps in proportion to how much of the traffic revisits the same pages. The price of a longer interval is a longer crash recovery (more WAL to replay) and a bigger `max_wal_size`.
5. A 5-minute interval generates 11.6 GB, far more than 1 GB, so the 1 GB soft limit triggers a checkpoint about every 1,024 MB / 38.6 MB/s = 28 s: checkpoints become "requested" rather than "timed", each one makes the next burst of FPIs larger (the FPI storm restarts), and throughput suffers (visible in `pg_stat_bgwriter`/`pg_stat_checkpointer` as `checkpoints_req` dominating). Set `max_wal_size` comfortably above the WAL per interval: at least 12 GB for this workload, with headroom (and enough disk). Check afterwards that timed checkpoints dominate. The exact headroom factor Postgres needs depends on `checkpoint_completion_target`; treat 12 GB as the floor, not the answer.

</details>

## Drill 5: Buffer pool hit math

`shared_buffers` is 256 MB. Assume a buffer hit costs 5 microseconds and a miss costs 100 microseconds (ignore the operating system's page cache for this drill).

1. How many 8 KB pages fit?
2. A 2 GB table (2,048 MB) is read by uniformly random point lookups. Hit ratio and average access time.
3. The same table, but 90 percent of accesses go to a hot 200 MB. Hit ratio and average time (the hot set is cached first; the rest of the cache serves the cold part uniformly).
4. A colleague proposes tripling the cache to 768 MB for the uniform workload of item 2. New hit ratio and average time. Is it worth it?
5. At what cache size does the uniform workload reach a 99 percent hit ratio?

<details><summary>Answer</summary>

1. 256 x 1,024 x 1,024 / 8,192 = 32,768 pages.
2. Hit ratio = 256 / 2,048 = 12.5 percent. Average = 0.125 x 5 + 0.875 x 100 = 0.625 + 87.5 = 88.1 microseconds.
3. The hot 200 MB fits. Remaining cache = 56 MB serves the cold 1,848 MB: 56 / 1,848 = 3.03 percent of cold accesses hit. Hit ratio = 0.9 + 0.1 x 0.0303 = 0.9030. Average = 0.903 x 5 + 0.097 x 100 = 4.52 + 9.70 = 14.2 microseconds. Skew is worth more than size: 6x faster than item 2 with the same cache.
4. 768 / 2,048 = 37.5 percent; average = 0.375 x 5 + 0.625 x 100 = 1.9 + 62.5 = 64.4 microseconds: 27 percent faster for 3x the memory. Uniform access is the worst case for caching (the curve is linear in cache size); you buy time at 0.5 microseconds per MB. Check whether the real workload is skewed (`pg_buffercache`, the hit ratio per table in `pg_statio_user_tables`) before paying.
5. Uniform access needs cache = 99 percent of the table: 2,028 MB. In practice the OS page cache is a second cache level under `shared_buffers` (a miss in Postgres can still be a 20 to 50 microsecond memory copy), which is why Postgres setups often use 25 percent of RAM for `shared_buffers` and leave the rest to the OS.

</details>

## Drill 6: Group commit

A WAL flush (`fsync`) takes 0.2 ms on NVMe, 2 ms on a cheap SSD and 10 ms on a spinning disk. Commits use `synchronous_commit = on`.

1. Maximum commit rate of one client doing one commit per flush, for each device.
2. 16 concurrent clients, all committing continuously, on the 2 ms device. Each flush covers every commit that arrived while the previous flush was running. Upper bound on commits per second? Typical commit latency?
3. Where does the bound stop being valid?
4. What does `synchronous_commit = off` change and what does it risk?

<details><summary>Answer</summary>

1. 1 / 0.0002 = 5,000 commits/s; 1 / 0.002 = 500/s; 1 / 0.010 = 100/s.
2. While one flush runs (2 ms), the other 15 clients' records queue; the next flush covers all of them. Up to 16 commits per 2 ms = 8,000 commits/s, 16x the single client. Commit latency is between one and two flush times: 2 to 4 ms. This is group commit: durability cost amortized over concurrent transactions. It requires concurrency; one client sees no benefit, and a single-threaded batch job should commit in batches of rows rather than per row.
3. When CPU or WAL insertion contention becomes the limit (on NVMe the bound 16 / 0.0002 = 80,000 is above what one Postgres instance sustains for small commits; the real ceiling is hardware-dependent and you should measure it), and when clients are not continuously committing (think time reduces overlap).
4. The commit returns before the flush. The WAL writer flushes within `wal_writer_delay` (200 ms default; the loss window is up to three times that). A crash loses the last few hundred milliseconds of committed transactions but never corrupts the database (no torn state: the WAL is replayed up to the last durable record). That is the same promise as the `interval:MS` policy of the project's KV store.

</details>

## Drill 7: Lost update across isolation levels

```sql
CREATE TABLE acct (id int PRIMARY KEY, bal int);
INSERT INTO acct VALUES (1, 100);
```

Two clients each want to add 10 to the balance. They read, compute in the application, and write the absolute value. Timeline (both transactions use the same isolation level):

| t | T1 | T2 |
|---|---|---|
| 0 | `BEGIN; SELECT bal FROM acct WHERE id=1;` (100) | |
| 0.3 | | `BEGIN; SELECT bal FROM acct WHERE id=1;` (100) |
| 1.0 | `UPDATE acct SET bal=110 WHERE id=1; COMMIT;` | |
| 1.8 | | `UPDATE acct SET bal=110 WHERE id=1; COMMIT;` |

1. Final balance and outcome of each transaction under READ COMMITTED, REPEATABLE READ and SERIALIZABLE.
2. Rewrite the update so that READ COMMITTED gives 120 and say why it does.
3. What must the application do under the stricter levels?

<details><summary>Answer</summary>

1. (Run on `postgres:16`.) READ COMMITTED: both commit, final 110. One increment is lost: T2 overwrote T1's value with a number computed from a stale read. REPEATABLE READ: T1 commits; T2's `UPDATE` fails with `ERROR: could not serialize access due to concurrent update` (SQLSTATE 40001), T2 is aborted, final 110, and exactly one increment is applied. SERIALIZABLE: the same error and the same final 110.
2. `UPDATE acct SET bal = bal + 10 WHERE id = 1`. Under READ COMMITTED, if the row was changed by a transaction that committed after the statement began, the updater waits for that transaction to finish, then re-reads the latest row version and recomputes the expression from it (the "EvalPlanQual" re-check): 100, then 110, then 120. Verified: final 120. (Under REPEATABLE READ the same statement fails with 40001 for the second updater, final 110, because the row changed after its snapshot was taken.)
3. Catch SQLSTATE 40001 (and 40P01 for deadlocks), roll back and retry the whole transaction from the start, with a bound and some jitter. The stricter levels convert silent anomalies into errors; a client that does not retry has traded wrong data for failed requests.

</details>

## Drill 8: Non-repeatable read and phantom

```sql
CREATE TABLE ph (id int PRIMARY KEY, grp int);
INSERT INTO ph VALUES (1, 1), (2, 1);
```

| t | T1 | T2 |
|---|---|---|
| 0 | `BEGIN; SELECT count(*) FROM ph WHERE grp=1;` | |
| 0.7 | | `BEGIN; INSERT INTO ph VALUES (3, 1); COMMIT;` |
| 1.5 | `SELECT count(*) FROM ph WHERE grp=1; COMMIT;` | |

1. What do T1's two counts show under READ COMMITTED, REPEATABLE READ and SERIALIZABLE?
2. What name does the SQL standard give the anomaly in the READ COMMITTED case, and how does Postgres's REPEATABLE READ differ from the standard's?
3. Replace the insert by `UPDATE ph SET grp = 2 WHERE id = 1` in T2. Counts?

<details><summary>Answer</summary>

1. READ COMMITTED: 2 then 3. REPEATABLE READ: 2 then 2. SERIALIZABLE: 2 then 2. Verified on `postgres:16`.
2. A phantom (a new row matching the predicate appears; a changed value in a row you already read would be a non-repeatable read). The standard allows phantoms at REPEATABLE READ; Postgres's REPEATABLE READ is snapshot isolation and does not show them (README 10.2). It still allows write skew (Drill 9), which the standard's SERIALIZABLE forbids and Postgres's SERIALIZABLE (SSI) does.
3. Moving the row out of the group is a non-repeatable read in the first level: READ COMMITTED sees 2 then 1; REPEATABLE READ and SERIALIZABLE see 2 then 2. The reasoning is identical: each READ COMMITTED statement takes a fresh snapshot, the stricter levels keep the first.

</details>

## Drill 9: Write skew

```sql
CREATE TABLE oc (name text PRIMARY KEY, on_call boolean);
INSERT INTO oc VALUES ('alice', true), ('bob', true);
```

Rule: at least one person stays on call. Each transaction checks the count and, if it is at least 2, takes itself off call.

| t | T1 (alice) | T2 (bob) |
|---|---|---|
| 0 | `BEGIN; SELECT count(*) FROM oc WHERE on_call;` (2) | |
| 0.7 | | `BEGIN; SELECT count(*) FROM oc WHERE on_call;` (2) |
| 1.0 | `UPDATE oc SET on_call=false WHERE name='alice'; COMMIT;` | |
| 1.7 | | `UPDATE oc SET on_call=false WHERE name='bob'; COMMIT;` |

1. Final `count(*) WHERE on_call` under READ COMMITTED, REPEATABLE READ and SERIALIZABLE, and the outcome of each transaction.
2. Why do the two updates not conflict? Why does `SELECT ... FOR UPDATE` on the rows read in the count not obviously help?
3. Give two fixes that keep the READ COMMITTED default for the rest of the application.

<details><summary>Answer</summary>

1. READ COMMITTED: both commit, final 0. REPEATABLE READ: both commit, final 0 (snapshot isolation allows write skew). SERIALIZABLE: one transaction (the later writer here) fails with `ERROR: could not serialize access due to read/write dependencies among transactions` (SQLSTATE 40001, "Canceled on identification as a pivot, during write"), the other commits, final 1. Which one is cancelled depends on timing; exactly one survives. Verified on `postgres:16`.
2. They write different rows, so no row-level write conflict exists: each transaction's read of the count depends on a row the other writes (a read-write dependency in both directions, a cycle). Locking the rows the check read would work if both transactions locked all rows of the team (`SELECT name FROM oc WHERE on_call FOR UPDATE`; `FOR UPDATE` cannot be combined with `count(*)`): then T2 blocks until T1 commits and, under READ COMMITTED, re-evaluates its locked rows and no longer sees alice as on call. Locking only "your own" row does not. The robust version locks a shared object.
3. (a) Lock a shared parent row first: `SELECT 1 FROM teams WHERE team = $1 FOR UPDATE` at the start of the transaction (serializes the transactions of a team; it is what the clinic's C09 uses). (b) Run only this transaction at SERIALIZABLE and retry on 40001. Others: a constraint trigger that rechecks the invariant under a lock, or an advisory lock keyed by team. State the cost: (a) adds a lock wait on a hot parent, (b) adds retries and a small CPU cost.

</details>

## Drill 10: Predicate re-check under READ COMMITTED

```sql
INSERT INTO acct VALUES (1, 100);   -- table from Drill 7, balance 100
```

Both transactions run `UPDATE acct SET bal = bal - 100 WHERE id = 1 AND bal >= 100`. T1 runs first and stays open for 1.5 s before committing; T2 starts 0.7 s later.

1. What does T2's `UPDATE` do, and what is the final balance, under READ COMMITTED?
2. And under REPEATABLE READ?
3. Why is this guarded decrement a safe way to avoid overdrafts under the default level?

<details><summary>Answer</summary>

1. T2 blocks on the row lock held by T1 until T1 commits, then re-reads the row's newest version (`bal = 0`), re-evaluates the `WHERE bal >= 100` predicate on it, finds it false and updates 0 rows. Final balance 0 (not -100). The application sees "UPDATE 0" and must treat it as "insufficient funds".
2. T2 fails with `ERROR: could not serialize access due to concurrent update` (40001) after T1 commits. Final balance 0. The application retries; the retry then sees `bal = 0` and updates 0 rows.
3. Because the check and the write are one statement operating on the locked, latest version of the row. The unsafe version is `SELECT bal` in the application, check, then `UPDATE SET bal = 0`: that is Drill 7. Rule: push the invariant into the `WHERE` clause of the write (or a constraint such as `CHECK (bal >= 0)`) rather than checking in the application.

</details>

## Drill 11: Reading EXPLAIN and choosing an index

The table `o` has 195,000 rows and a primary key only. User 4430 has 8 orders, 3 of them `paid`.

```sql
EXPLAIN (ANALYZE, BUFFERS)
SELECT id, total_cents, created_at FROM o
WHERE user_id = 4430 AND status = 'paid' ORDER BY created_at DESC LIMIT 20;
```

```
Limit  (cost=4909.01..4909.02 rows=1 width=24) (actual time=20.424..20.425 rows=3 loops=1)
  Buffers: shared hit=1987
  ->  Sort  (cost=4909.01..4909.02 rows=1 width=24) (actual time=20.423..20.423 rows=3 loops=1)
        Sort Key: created_at DESC
        Sort Method: quicksort  Memory: 25kB
        ->  Seq Scan on o  (cost=0.00..4909.00 rows=1 width=24) (actual time=1.119..20.391 rows=3 loops=1)
              Filter: ((user_id = 4430) AND (status = 'paid'::text))
              Rows Removed by Filter: 194997
              Buffers: shared hit=1984
Planning Time: 0.607 ms
Execution Time: 20.456 ms
```

1. Apply the checklist: estimate versus actual rows, rows removed, buffers, where the time goes.
2. Choose among: (a) `(user_id)`, (b) `(user_id, created_at DESC)`, (c) `(user_id, status, created_at DESC)`, (d) `(status, user_id, created_at)`, (e) `(created_at DESC)`. Justify.
3. What changes in the plan with your choice? (Predict the node types and the buffers.)
4. Name the write cost.

<details><summary>Answer</summary>

1. The estimate (`rows=1`) is close to the actual (`rows=3`): statistics are fine, this is not an estimation problem. `Rows Removed by Filter: 194,997` of 195,000 (99.998 percent) and `Buffers: shared hit=1984`: the scan read the whole table to return 3 rows. All the time (20.4 of 20.5 ms) is in the `Seq Scan`; the sort of 3 rows is free. The signature of a missing index: tiny result, huge removed-by-filter, buffers equal to `relpages`.
2. (c). Equality columns first (`user_id`, then `status`), then the `ORDER BY` column last in the requested direction, so the index returns exactly the matching rows already in order: no filter, no sort, and the `LIMIT` can stop after 20 index entries. (a) finds the user's rows but then filters status and sorts (fine here, with 8 rows per user; bad for a heavy buyer with 50,000). (b) returns the user's rows in the right order and filters `status` in the heap: good when most of the user's orders are `paid`, wasteful when the status is rare. (d) puts the low-cardinality column first and cannot serve queries without `status`. (e) would walk the whole table in time order looking for the user: terrible for a user with few orders. If other queries filter `user_id` alone, (c) still serves them (it is a prefix) at the price of a larger index.
3. Verified plan: `Limit -> Index Scan using o_usc on o`, `Index Cond: ((user_id = 4430) AND (status = 'paid'))`, no `Sort`, no `Rows Removed`, `Buffers: shared hit=6 read=3` (9 pages instead of 1,984), execution 0.23 ms instead of 20.5 ms (the unindexed measurement above); about 90x at this size and growing with the table, since the seq scan is linear and the index lookup is logarithmic.
4. Every insert into `o` now maintains one more B-tree (roughly 20 to 30 percent more work per insert with one extra index, more with several), every update of `user_id`, `status` or `created_at` makes the update non-HOT, and the index costs about 36 bytes per row (here: 195,000 rows x 36 = 7 MB; at 20 M rows, 700 MB or more). Prove the index is used (`pg_stat_user_indexes.idx_scan`) and that the write cost is acceptable (`pgbench` insert test) before keeping it.

</details>

## Drill 12: Estimate versus actual

A table `orders` of 200,000 rows was analyzed. Afterwards, 5,000 rows were changed to `status = 'on_hold'`, a value that did not exist when statistics were gathered. No `ANALYZE` has run. There is an index on `status` and an index on `created_at`. The 5,000 held orders are the most recent ones.

```sql
EXPLAIN (ANALYZE, TIMING OFF)
SELECT id, user_id, total_cents, created_at FROM orders
WHERE status = 'on_hold' ORDER BY created_at DESC LIMIT 20;
```

```
Limit  (cost=7.08..7.09 rows=1 width=32) (actual rows=20 loops=1)
  ->  Sort  (cost=7.08..7.09 rows=1 width=32) (actual rows=20 loops=1)
        Sort Key: created_at DESC
        Sort Method: top-N heapsort  Memory: 27kB
        ->  Index Scan using orders_status on orders  (cost=0.42..7.07 rows=1 width=32) (actual rows=5000 loops=1)
Execution Time: 2.542 ms
```

After `ANALYZE orders`:

```
Limit  (cost=0.42..59.61 rows=20 width=32) (actual rows=20 loops=1)
  ->  Index Scan Backward using orders_created_user on orders  (cost=0.42..14403.91 rows=4867 width=32) (actual rows=20 loops=1)
Execution Time: 0.126 ms
```

1. Which node is the first one whose estimate is wrong, by what factor, and why is it wrong?
2. Why did the planner choose the first plan with the wrong estimate, and the second with the right one?
3. How will this plan behave at 20 M rows with a 500,000-row hold batch?
4. Give two fixes, one immediate and one that prevents the next occurrence. Which levers exist if you cannot change statistics?

<details><summary>Answer</summary>

1. The `Index Scan using orders_status`: estimated 1 row, actual 5,000, a factor of 5,000 (and the same error propagates to the `Sort` and the `Limit`). The value `'on_hold'` is not in the most-common-values list of `pg_stats` for `status` (collected before the batch), and every other status together covers 100 percent of the sample, so the estimate for an unseen value collapses to about one row. Not a bug in the planner: it knew nothing about the new value.
2. With `rows=1`, fetching "all the on_hold rows through the status index and sorting the one row" costs 7 units; walking the `created_at` index backwards until 20 matches are found looks expensive, because the planner thinks matching rows are almost nonexistent and the walk would run through most of the table. With the right estimate (2.4 percent of rows match), the backward walk finds 20 matches within roughly the first 800 index entries (20 / 0.024) and costs 59. The first plan was optimal for a world with one held order.
3. The first plan fetches and sorts 500,000 rows for a top-20: expected to be hundreds of milliseconds to a second or more (not measured at that size), against sub-millisecond for the backward walk. The ratio grows with the batch size. At smoke scale it was 2.5 ms versus 0.13 ms (20x).
4. Immediate: `ANALYZE orders`. Prevention: autovacuum analyzes after `autovacuum_analyze_threshold + scale_factor x reltuples` row changes: 50 + 0.1 x 20,000,000 = 2,000,050 at 20 M rows, so a 500,000-row batch (2.5 percent) never triggers it. Lower the scale factor for this table (`ALTER TABLE orders SET (autovacuum_analyze_scale_factor = 0.005)` gives 100,050) or make the batch job end with an `ANALYZE`. If you cannot touch statistics (a table you do not own, a batch you cannot end with `ANALYZE`): give the planner an access path where the right plan is the only reasonable one (an index matching the filter and order, for example a partial index on `status = 'on_hold'`), cap the damage with `statement_timeout`, and for prepared statements check `plan_cache_mode` (a generic plan ignores the parameter's actual selectivity). Do not fix it with `enable_*` switches in production.

</details>

## Drill 13: Composite index design for four queries

A multi-tenant table `events(tenant_id, created_at, status, ...)` with 500 M rows and five status values. Queries:

* Q1: `WHERE tenant_id = ? AND created_at >= ? ORDER BY created_at` (2,000 qps)
* Q2: `WHERE tenant_id = ?` (500 qps)
* Q3: `WHERE created_at >= ?` (a nightly job, once per day, scanning yesterday)
* Q4: `WHERE tenant_id = ? AND status = ? ORDER BY created_at DESC LIMIT 50` (1,000 qps)

1. Give the smallest set of indexes that serves all four well.
2. Which queries use which index?
3. When could one index be dropped?
4. What would you do for Q3?

<details><summary>Answer</summary>

1. Two indexes: `(tenant_id, created_at)` and `(tenant_id, status, created_at DESC)`.
2. Q1: the first (equality, then range and order on the next column: seek to the tenant and the date, read in order). Q2: the first (a prefix; the second also works but is larger because of `status`, so the planner picks the smaller). Q4: the second (equality, equality, order: the first 50 index entries are the answer). Q3: neither (the leading column is `tenant_id`, which Q3 does not constrain; without skip scan, which Postgres 16 does not have, the index cannot seek).
3. If `status` is common enough that Q4 can use `(tenant_id, created_at)` with a backward scan and a filter on `status`, the second index can be dropped: the scan stops after 50 matches, which takes about 50 / selectivity entries. With five roughly equal statuses that is about 250 entries per query, tolerable; with a status holding 0.5 percent of rows it is 10,000 entries per query at 1,000 qps. Measure `Buffers` for Q4 with the rarest status that users actually query before dropping. The write side: each index costs maintenance on every insert and makes updates of its columns non-HOT.
4. A nightly job over yesterday's rows is a range scan over about 0.2 percent of an append-mostly table. If `created_at` correlates with physical order, a BRIN index on `created_at` (tiny, almost free to maintain) serves it; otherwise a parallel sequential scan is acceptable for a job that runs once a day. Do not put a B-tree on `created_at` alone for a query that runs once per day at 500 M rows (tens of GB of index and write cost for a job that does not need it).

</details>

## Drill 14: Nested loop versus hash join

`orders` has 20 M rows (220,000 pages), an index on `orders(user_id)`, and about 10 orders per user. `users` has 2 M rows. Query: orders of the users in a filtered set. Model (assumptions, not the planner's exact formula): a nested loop costs, per outer user, 3 index pages plus 10 heap pages, all random reads at cost 4.0 (`random_page_cost`); a hash join costs one sequential scan of `orders` at 1.0 per page, plus building a hash of the filtered users (ignore its cost).

1. Cost of each plan when the filter selects 200 users.
2. Cost of each when it selects 200,000 users.
3. The crossover number of users.
4. Name two reasons the real planner's crossover is higher than yours.
5. When is a merge join the right answer?

<details><summary>Answer</summary>

1. Nested loop: 200 x 13 pages x 4.0 = 10,400. Hash join: 220,000 x 1.0 = 220,000. The nested loop wins by a factor of 21.
2. Nested loop: 200,000 x 13 x 4.0 = 10,400,000. Hash join: 220,000. The hash join wins by a factor of 47.
3. 13 x 4.0 x n = 220,000, so n = 4,231 users (0.2 percent of the user table). Below it, probe with the index; above it, scan once.
4. The upper index levels are always cached, so a probe costs about 1 index page read plus the heap pages, not 3 (the real model gives `effective_cache_size` credit); heap pages of one user are often clustered together (correlation), so 10 rows are fewer than 10 page reads; and the planner also considers a bitmap scan for the middle range. All three move the crossover up (toward tens of thousands of users).
5. When both inputs are already available in join-key order (index scans on both sides, or a presorted pipeline) and are large, or when the output must be sorted on the join key anyway: it reads both inputs once and needs no hash memory. Use `EXPLAIN` to see `Sort` nodes inside the merge: if the planner has to sort both sides it is rarely the winner.

</details>

## Drill 15: Deadlock cycle detection

Four transactions and the row locks they hold and wait for:

| Txn | Holds | Waits for |
|---|---|---|
| T1 | row A | row B |
| T2 | row B | row C |
| T3 | row C | row A |
| T4 | row D | row A |

1. Draw the wait-for graph. Which transactions are in a cycle?
2. Which transactions can be chosen as the victim?
3. In the real two-transaction case below, which one did Postgres abort?
4. Fix the application so the cycle cannot form.

Two-transaction experiment (verified on `postgres:16`, default `deadlock_timeout` of 1 s):

| t | A | B |
|---|---|---|
| 0.0 | `BEGIN; UPDATE acct SET bal=bal+1 WHERE id=1;` | |
| 0.2 | | `BEGIN; UPDATE acct SET bal=bal+1 WHERE id=2;` |
| 0.5 | `UPDATE ... WHERE id=2;` (waits) | |
| 0.8 | | `UPDATE ... WHERE id=1;` (waits; cycle closed) |

<details><summary>Answer</summary>

1. Edges: T1 waits for the holder of B = T2; T2 waits for the holder of C = T3; T3 waits for the holder of A = T1; T4 waits for the holder of A = T1. The graph is T1 -> T2 -> T3 -> T1 (a cycle) and T4 -> T1 (a tail attached to the cycle). T1, T2 and T3 are in the cycle; T4 is not.
2. One of T1, T2, T3. T4 is blocked but will proceed as soon as the cycle is broken and T1 finishes; aborting it would not resolve the deadlock. The check runs in each waiting backend after `deadlock_timeout` and a backend aborts itself only if it finds itself in a cycle.
3. A was aborted: `ERROR: deadlock detected` ("Process ... waits for ShareLock on transaction ...; blocked by process ..."), `Reason: while updating tuple (0,2)`, and B committed. A had been waiting since t = 0.5, B since t = 0.8; A's timer fired first, at t = 1.5, when B was already waiting, so A found the cycle and cancelled itself. The general rule: the first waiter whose timer fires after the cycle closed is the victim, which is usually the longest waiter. If the cycle closes after the earlier waiters' timers fired, the one that closed it is the victim at its own timer. Do not rely on either.
4. Acquire locks in a canonical order. A transaction that updates two rows updates them in ascending id order, or locks them first with `SELECT ... FROM acct WHERE id IN (1, 2) ORDER BY id FOR UPDATE`. Also: keep transactions short, set `lock_timeout` for operations that should fail fast, and retry on SQLSTATE 40P01. The application must still handle deadlocks that remain (for example through foreign keys or index locks), not only prevent the known ones.

</details>

## Drill 16: Bloat and autovacuum arithmetic

A table holds 10 million live rows of 100 bytes of data. Row overhead is 24 B header + 4 B line pointer, so 128 B per row, 63 rows per page (8,168 / 128 = 63.8). Workload: 3 million updates per day, none HOT (they change an indexed column). Defaults: `autovacuum_vacuum_threshold = 50`, `autovacuum_vacuum_scale_factor = 0.2`.

1. Live heap size.
2. Number of dead tuples that triggers autovacuum, and how often (in hours) it fires.
3. Dead fraction just before each vacuum and the steady-state heap size.
4. Set `autovacuum_vacuum_scale_factor = 0.02`: threshold, interval and steady-state size.
5. A reporting session has been `idle in transaction` for three days. What happens to your numbers?

<details><summary>Answer</summary>

1. 10,000,000 / 63 = 158,731 pages x 8,192 = 1.30 GB.
2. 50 + 0.2 x 10,000,000 = 2,000,050 dead tuples. At 3,000,000 / 24 = 125,000 dead tuples per hour: 2,000,050 / 125,000 = 16.0 hours.
3. Before each vacuum: 2,000,050 / 12,000,050 = 16.7 percent of tuples are dead. Steady-state heap (live plus the dead that accumulate before vacuum, once their space is reused): 12,000,050 / 63 = 190,477 pages = 1.56 GB, 20 percent above the live size. The indexes bloat in the same proportion and cannot reuse space as flexibly.
4. 50 + 0.02 x 10,000,000 = 200,050 dead tuples, reached every 1.6 hours; steady state 10,200,050 / 63 = 161,906 pages = 1.33 GB (2 percent above live). The price is 10x more vacuum runs (each scanning only pages with dead tuples, thanks to the visibility map). Usually worth it for hot tables; the default fits cold ones.
5. Vacuum cannot remove any tuple version that a snapshot held by that session might still need (the xmin horizon is pinned three days back). Autovacuum keeps running and reports dead tuples it could not remove; the dead count only grows: 3 days x 3 M = 9 M dead tuples (a heap close to 2x the live data, without HOT) and rising, with no way to reclaim it until the session ends. Find it with `SELECT pid, xact_start, state FROM pg_stat_activity WHERE state <> 'idle' ORDER BY xact_start`, prevent it with `idle_in_transaction_session_timeout`, and remember that prepared transactions and replication slots hold the horizon too. HOT updates (changing only unindexed columns, with `fillfactor` below 100) avoid the bloat at the source.

</details>

## Drill 17: MVCC visibility

A statement runs with this snapshot: `xmin = 100` (every transaction below 100 had finished), `xmax = 105` (every transaction at or above 105 had not started), in-progress list `xip = {102, 104}`. Transaction facts (as of the time you look): 90 to 101 committed except 103 which aborted; 102 and 104 committed after the snapshot was taken; 106 committed.

| Tuple | xmin | xmax (0 = none) |
|---|---|---|
| T1 | 90 | 0 |
| T2 | 101 | 0 |
| T3 | 102 | 0 |
| T4 | 95 | 103 |
| T5 | 95 | 101 |
| T6 | 95 | 104 |
| T7 | 106 | 0 |
| T8 | 97 | 102 |

1. Which tuples does this snapshot see?
2. A later READ COMMITTED statement in the same transaction takes a new snapshot after everything above has committed (103 still aborted). Which tuples does it see?
3. Which of the eight tuples can vacuum remove, if the oldest snapshot anywhere in the system is this one?

<details><summary>Answer</summary>

Rule: a tuple is visible if its creator is committed and visible to the snapshot (xmin < snapshot xmax and not in xip), and its deleter is absent, aborted, or not visible to the snapshot (xmax >= snapshot xmax or in xip).

1. T1 yes (creator long committed, no deleter). T2 yes (101 committed before the snapshot, not in xip). T3 no (102 was in progress at the snapshot, so its insert is not visible even though it committed since). T4 yes (the deleter 103 aborted, so the delete never happened). T5 no (101 deleted it, committed before the snapshot). T6 yes (the deleter 104 was in progress at the snapshot: the delete is not visible). T7 no (106 is at or above `xmax`, it had not started). T8 yes (deleter 102 was in progress at the snapshot, so the row is still visible to it). Visible: T1, T2, T4, T6, T8 (five).
2. Everything now committed except 103: T1 yes; T2 yes; T3 yes (102 committed); T4 yes (deleter aborted); T5 no; T6 no (104 committed the delete); T7 yes (106 committed); T8 no (102 committed the delete). Visible: T1, T2, T3, T4, T7 (five, a different five). This is why READ COMMITTED sees concurrent commits between statements and REPEATABLE READ does not.
3. A dead version is removable only when its deleter committed and is older than every snapshot's horizon, here `xmin = 100`: the deleter's id must be below 100. T5's deleter is 101, T6's is 104, T8's is 102: all at or above 100, so a snapshot like this one might still need them. None of the eight tuples can be removed (T4's deleter aborted, which makes T4 live, not dead). The takeaway: one old snapshot pins every deleted version whose deleter is at or above its horizon, which is how a forgotten session produces the bloat of Drill 16.

</details>

## Drill 18: Pool sizing

A service sends 1,200 transactions per second to Postgres, each holding a connection for 25 ms on average (client waits included). The database server has 16 cores. There are 60 app instances.

1. Average number of busy connections (Little's law).
2. Pool size for 70 percent utilization.
3. Compare with each instance holding its own pool of 20.
4. What happens with a pool of 10? With a pool of 150?
5. A transaction pooler is in front. List three things that break in transaction mode and how to adapt.

<details><summary>Answer</summary>

1. L = lambda x W = 1,200 x 0.025 = 30 busy connections on average.
2. 30 / 0.7 = 43 connections, so a pool of 40 to 45. That is within the usual rule of thumb of 2 to 4 times the core count (32 to 64 for 16 cores): beyond that more connections add context switching, lock contention and memory, not throughput.
3. 60 instances x 20 = 1,200 connections: six times the `max_connections` of 200 in this module's stack, each a process with its own memory, and at any moment about 30 of them are working. Connections are not capacity; a transaction pooler or a much smaller per-instance pool (1 or 2 per instance plus a shared pooler) removes the mismatch.
4. Pool of 10: throughput is capped at 10 / 0.025 = 400 transactions per second, far below the 1,200 offered; the queue in front of the pool grows without bound (utilization above 100 percent), so latency climbs until timeouts. Pool of 150: nothing breaks for this load (30 busy), but a spike now lets 150 queries execute at once on 16 cores, each slower, with more memory (work_mem times operations times connections) and lock contention; the system fails less gracefully than a smaller pool that queues the excess. Size to demand with headroom, not to the maximum.
5. Session state: `SET` (use `SET LOCAL` inside the transaction or set per-role defaults), session-level advisory locks (use transaction-level `pg_advisory_xact_lock`), `LISTEN/NOTIFY` and session-level prepared statements (use protocol-level support in a recent PgBouncer, or disable them in the driver), plus anything that expects the same backend between statements such as `WITH HOLD` cursors and temporary tables. Verify against your PgBouncer version rather than from memory.

</details>

## Scoring yourself

Count a drill as correct if the numbers are within 5 percent (10 percent for drills 4, 5 and 14, which rest on stated assumptions) and the reasoning names the mechanism. Fewer than 12 of 18 on the first pass: redo Labs 2, 7 and 9 before the project. Drills 7 to 10 and 15 are the ones interviewers ask in person; practice them until you can run the trace aloud in under two minutes.
