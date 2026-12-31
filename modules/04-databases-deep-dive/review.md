# Module 04 review: databases deep dive

Part 1 is 22 self-check questions: answer each aloud or in two to five sentences before opening the answer. Part 2 is four interview-style prompts with a scoring rubric: practice them aloud against a timer, ideally with another person scoring you. If you cannot answer more than five questions of Part 1 without looking, reread the lesson sections cited in the answers and redo the matching lab before attempting the project.

Section numbers refer to this module's `README.md`; lab numbers to `labs.md`.

---

## Part 1: self-check questions

### Storage and the buffer pool

**Q1.** A table's rows are 60 bytes of data each, yet `pg_relation_size / count(*)` reports 90 bytes per row. Where do the 30 bytes go, and which cheap change can shrink the table by 10 to 30 percent?

<details><summary>Answer</summary>

Each tuple has a 24-byte header (transaction ids, command id, ctid, flags, null bitmap offset), each row needs a 4-byte line pointer in the page header area, and attributes are aligned to their natural boundary (an 8-byte `bigint` starts at a multiple of 8, a 4-byte `integer` at a multiple of 4), so narrow columns before wide ones leave padding. 60 + 24 + 4 = 88, and padding plus the page header's share (24 bytes per 8 KB page) accounts for the rest. The cheap change is to order columns widest-first (`bigint`, `timestamptz`, then `integer`, `smallint`, `boolean`, and variable-length `text` last): Lab 1 task 7 measures about 30 percent for a deliberately bad order. It cannot be changed in place; it needs a rewrite, so decide at design time. (README 3.1 and 3.3.)

</details>

**Q2.** Why does one `SELECT * FROM big_table` not evict your hot working set from `shared_buffers`, and what does a cold versus a warm measurement tell you?

<details><summary>Answer</summary>

Large sequential scans use a small ring buffer (256 KB for sequential scans) and recycle those buffers instead of taking free or victim buffers from the main pool, so scan pages do not displace the pages hot queries need. Eviction in the main pool is clock-sweep with usage counts (a hit raises the count, up to 5; the sweeping hand decrements and evicts at zero), cheap and a rough LRU. Cold versus warm: a buffer hit costs about 100 ns to a few microseconds, an SSD random read about 100 microseconds, a spinning disk about 10 ms, so the same query can differ by two to four orders of magnitude. Always state which you measured; `EXPLAIN (ANALYZE, BUFFERS)` shows `shared hit` versus `read`, and the operating system's page cache is a second level beneath `shared_buffers`. (README 3.2, Lab 2.)

</details>

### The log and durability

**Q3.** State the write-ahead rule, and say what is written at commit and what is not.

<details><summary>Answer</summary>

A modified data page may not be written to disk before the log records describing the change are durable. At commit, only the WAL needs to reach stable storage (one sequential flush covering the commit record); the modified data pages stay in the buffer pool and are written later by the background writer and the checkpointer. After a crash, redo replays WAL records from the last checkpoint's redo point to bring pages to the state at the last durable record; transactions without a durable commit record are invisible (their tuple versions remain in the heap until vacuum). Hence commit costs a sequential log write, not many random page writes. (README 4.1 to 4.3.)

</details>

**Q4.** What is the difference between `synchronous_commit = off` and `fsync = off`? Which would you ever use in production?

<details><summary>Answer</summary>

With `synchronous_commit = off` the commit returns before the WAL is flushed; the WAL writer flushes within about three times `wal_writer_delay` (about 600 ms with the default 200 ms). A crash loses up to that window of acknowledged commits, but the database stays consistent (WAL order and the write-ahead rule still hold). With `fsync = off` Postgres never forces anything to disk, so after an operating-system crash or power loss the cluster can be corrupted (pages written out of order relative to the WAL, torn pages, and no durable log) and must be restored from backup. `synchronous_commit = off` is legitimate for loss-tolerant, high-rate data (click events, metrics) and can be set per transaction or per role. `fsync = off` is for throwaway bulk loads that you will redo if the machine dies. (README 4.4, Lab 4.)

</details>

**Q5.** What does a checkpoint bound, and what are the costs of making the interval longer or shorter? Why does WAL volume spike right after a checkpoint?

<details><summary>Answer</summary>

A checkpoint writes all dirty buffers and records a redo point, so crash recovery only replays WAL from that point: it bounds recovery time and lets old WAL segments be recycled. A longer interval (`checkpoint_timeout`, `max_wal_size`) means fewer full-page images, less total WAL and smoother I/O, but a longer crash recovery and more disk for WAL. A shorter interval does the reverse and, if too short, causes I/O storms. After a checkpoint, the first modification of every page logs a full 8 KB image (`full_page_writes`, protection against torn pages), so WAL per update is high until the hot pages have been touched once; with a table much larger than the working set it stays high all interval (Drill 4: 38.6 MB/s versus 0.6 MB/s). If `max_wal_size` is too small, checkpoints are forced early ("requested") and the effect worsens. Watch `log_checkpoints` and the checkpoint statistics views. (README 4.2.)

</details>

**Q6.** You write a new file (a snapshot, an SSTable, a WAL segment) and rename it into place. What must you `fsync`, in which order, and what can go wrong if you skip a step?

<details><summary>Answer</summary>

Write the contents to a temporary file, `fsync` the file (data durable), `rename` it to its final name (atomic in the namespace), then `fsync` the containing directory (so the directory entry itself is durable). Skipping the file `fsync` risks the new name pointing at empty or partial content after a crash; skipping the directory `fsync` risks the new file vanishing (or the old name coming back) after power loss; renaming before the file is synced risks atomically publishing garbage. Also: an `fsync` error must be treated as fatal and never retried blindly (fsyncgate, 2018: after a failed `fsync` Linux could mark pages clean, so a retry "succeeded" with data missing). Part B of the project makes you do this for the log header. (README 4.4.)

</details>

**Q7.** A crash leaves half of the last record in your log. How does recovery know, and why must it truncate the file before accepting new writes?

<details><summary>Answer</summary>

Each record carries its length and a checksum (CRC-32 or stronger) over its body; replay accepts a record only if the whole body is present and the checksum matches (plus, optionally, a dense sequence number), and stops at the first invalid record: everything before it was fully written, so the torn tail is exactly "the transaction that never committed". Truncating to the end of the last valid record before appending matters because otherwise new records would be written after the garbage; the next replay would stop at the garbage and never see them, silently losing acknowledged writes. A bad record followed by valid records is different: that is mid-log corruption, not a torn tail, and silently stopping would drop acknowledged data; a careful implementation refuses to start (Part B, KR9). (README 4.4, 17.1.)

</details>

### Index structures

**Q8.** "A B-tree lookup is O(log N)": say what is true about the real cost for a table of 500 million rows with a `bigint` key, and explain what changes with a random UUID text key.

<details><summary>Answer</summary>

Fanout is about 365 entries per 8 KB page for a `bigint` key, so 500 M rows need 1.37 M leaf pages (11 GB), 3,754 pages above them, 11 above those and a root: four levels. All the upper levels together are about 31 MB and stay cached, so a point lookup costs one uncached leaf read plus one heap read: two random I/Os, regardless of N within a huge range. The depth is not what you pay for. A 36-character text key has fanout about 140, five levels and a 29 GB leaf level, which costs cache and write bandwidth rather than lookup depth. Random UUIDs also insert at random leaf positions: every insert touches a random leaf (likely uncached), leaves split at random leaving pages about 69 percent full, and after each checkpoint each touched leaf logs a full-page image; a time-ordered key inserts at the right edge, which stays hot and packed. (README 5.1, 5.2, Drill 1.)

</details>

**Q9.** Give the main reason to choose an LSM engine over a B-tree for a workload, and name two costs you accept.

<details><summary>Answer</summary>

Write-heavy workloads: an LSM turns random writes into sequential ones (WAL plus memtable flushes, immutable sorted runs), sustaining a much higher ingest rate on the same disk and compressing well because runs are immutable and sorted. Costs: compaction work (write amplification of 10 to 30 for leveled compaction, lower but with higher read and space amplification for tiered), read amplification (a point read may consult several runs, softened by Bloom filters; range scans cannot use them), space amplification during compaction, and write stalls when compaction falls behind flushes. A B-tree gives predictable read latency, in-place updates and simple range scans, at the price of random writes and page splits. The honest answer names the amplification trade-off (RUM) and measures the workload instead of quoting "LSM is faster for writes". (README 6.1 to 6.4, Drills 2 and 3.)

</details>

**Q10.** Name four reasons an index exists but the planner does not use it, and the fix for each.

<details><summary>Answer</summary>

(1) The predicate wraps the column in a function or cast (`lower(email) = ...`, `created_at::date = ...`, a type mismatch such as `bigint_col = '5'::numeric`): rewrite the predicate to be sargable (a range on the bare column), or build an expression index that matches exactly (and which must be on an immutable expression: `timestamptz::date` is not). (2) The leading index column is not constrained (composite index in the wrong order; Postgres 16 has no skip scan): build an index whose leading columns are the equality columns. (3) The predicate is not selective enough, or the table is small, so a sequential or bitmap scan is genuinely cheaper: verify with timings before forcing anything. (4) Stale or missing statistics make the planner expect the wrong row count: `ANALYZE`, a lower analyze threshold, or extended statistics for correlated columns. Also: a leading wildcard `LIKE '%x'` (trigram GIN), `OR` across columns (`UNION` or a bitmap OR), and a data type that needs a non-default operator class. (README 12, 16; clinic cases C01 to C03, C08.)

</details>

**Q11.** What does an extra index cost on the write path, and what is a HOT update?

<details><summary>Answer</summary>

Every insert adds an entry to every index (with a descent, possible page split, and WAL records for each); every delete leaves dead index entries until vacuum; and an update of any indexed column writes new entries in all indexes. A **HOT** (heap-only tuple) update is an update that changes no indexed column and finds room on the same heap page: the new version is chained from the old one inside the page, no index entry is added, and dead versions can be pruned in-page without a vacuum. Consequences: do not index frequently updated columns without need; leave free space (`fillfactor` below 100) on hot update-heavy tables; and check `n_tup_hot_upd / n_tup_upd` in `pg_stat_user_tables`. Measure the write cost (a `pgbench` insert test before and after) before keeping an index, and remove indexes with `idx_scan = 0`. (README 8.3, clinic C07 and CR5.)

</details>

### MVCC and vacuum

**Q12.** How does Postgres implement `UPDATE` and `ROLLBACK`, and what follows for vacuum, for long transactions and for the cost of a rollback?

<details><summary>Answer</summary>

An `UPDATE` marks the old tuple version dead for later transactions (`xmax` set to the updater) and inserts a new version with its own `xmin`; readers decide visibility from tuple headers and their snapshot, so readers never block writers and vice versa. A rollback just records the transaction as aborted in the commit-status log; the versions it created become invisible instantly: rollback is O(1), but the dead versions stay in the heap (Lab 1 break-it step: a failed `COPY` leaves 200,000 dead tuples). Vacuum removes versions that no snapshot can still see and updates the visibility map and free-space map; it cannot remove anything newer than the oldest snapshot's horizon (`xmin`), so a long transaction, an `idle in transaction` session, a lagging replication slot with `hot_standby_feedback` or a prepared transaction pins dead tuples cluster-wide and causes bloat. Undo-log systems (InnoDB, Oracle) pay differently: rollback is expensive, but old versions live in a separate undo space. (README 8.1 to 8.4.)

</details>

**Q13.** A table is three times larger than its live data. List how you would confirm the cause, three ways to fix it, and how to keep it from recurring.

<details><summary>Answer</summary>

Confirm: `pg_stat_user_tables` (`n_dead_tup`, `n_live_tup`, `last_autovacuum`, `n_tup_hot_upd`), `pg_relation_size` versus an estimate of live bytes or the `pgstattuple` extension, the oldest `xact_start` in `pg_stat_activity` (horizon held back), and whether autovacuum is disabled or too lazy for the table's churn. Fix: ordinary `VACUUM` makes dead space reusable but does not shrink the file (it returns only empty pages at the end); `VACUUM FULL` or `CLUSTER` rewrites the table and shrinks it but takes `ACCESS EXCLUSIVE` for the duration, so use it in a window with `lock_timeout`; an online rewrite tool (`pg_repack`, an extension) or a logical copy-and-swap avoids the long lock. Prevent: remove the pinned horizon (timeouts: `idle_in_transaction_session_timeout`), set per-table autovacuum scale factors (0.02 instead of 0.2 for hot tables), make updates HOT (drop unused indexes, lower `fillfactor`), and alert on dead-tuple ratio and transaction age. (README 8.2, clinic C07, Drill 16.)

</details>

### Transactions, isolation and locks

**Q14.** Which isolation levels does Postgres actually implement, and what does each prevent? Fill in the table from memory: dirty read, non-repeatable read, phantom, lost update, write skew.

<details><summary>Answer</summary>

Postgres implements three distinct behaviors: `READ UNCOMMITTED` is the same as `READ COMMITTED`; `READ COMMITTED` (the default) takes a new snapshot per statement; `REPEATABLE READ` is snapshot isolation (one snapshot per transaction); `SERIALIZABLE` is snapshot isolation plus predicate-lock tracking (SSI).

| | Dirty read | Non-repeatable read | Phantom | Lost update | Write skew |
|---|---|---|---|---|---|
| READ COMMITTED | no | possible | possible | possible for read-modify-write in the app (not for `SET x = x + 1`) | possible |
| REPEATABLE READ | no | no | no (stronger than the standard) | no: the second updater gets 40001 | possible |
| SERIALIZABLE | no | no | no | no | no: one transaction gets 40001 |

Verified traces are in Drills 7 to 10. The price of the stricter levels is aborts that the application must retry. (README 10.)

</details>

**Q15.** Write skew: give an example from outside the on-call domain and three ways to prevent it, with the failure mode of each.

<details><summary>Answer</summary>

Example: a meeting-room booking. Two transactions check that no booking overlaps 10:00 to 11:00, both see none, each inserts a different row (their own booking), both commit; the invariant "no overlaps" is broken although no row was updated twice. (Also: two users claiming the last seat when the seats are separate rows, a unique username check done as `SELECT` then `INSERT` without a unique index, and a account-withdrawals balance split over rows.) Prevention: (1) a declarative constraint where one exists: a unique index, or an exclusion constraint (`EXCLUDE USING gist (room WITH =, tsrange(...) WITH &&)`, which needs the `btree_gist` extension for the equality part) which enforces non-overlap at commit regardless of isolation; the cost is that the invariant must be expressible. (2) Lock a shared object first (`SELECT ... FOR UPDATE` on the room or team row, or an advisory lock): serializes the contending transactions; failure modes are lock waits on a hot parent and deadlocks if locking order varies. (3) Run the transaction at SERIALIZABLE and retry on SQLSTATE 40001: no design change to the data, but every call site needs a retry loop and throughput drops under contention. (README 10.4, clinic C09.)

</details>

**Q16.** A job queue table is polled by 20 workers. Show the query that lets each worker claim a job without blocking the others, and name two ways it still goes wrong.

<details><summary>Answer</summary>

```sql
UPDATE jobs SET state = 'running', claimed_by = $1
WHERE id = (SELECT id FROM jobs WHERE state = 'queued' ORDER BY id
            FOR UPDATE SKIP LOCKED LIMIT 1)
RETURNING id, payload;
```

`FOR UPDATE SKIP LOCKED` skips rows another worker has locked instead of waiting, so workers take disjoint jobs. It goes wrong when: (1) the claiming transaction stays open while the job runs (the worker dies holding the lock and the job's visibility is ambiguous): claim and commit quickly, mark the row `running` with a lease timestamp, and have a reaper reset expired leases; a long transaction also holds back vacuum; (2) the queue table bloats (every claim and completion creates dead versions) and `ORDER BY` scans through dead rows: vacuum aggressively, partial index on `state = 'queued'`, or delete completed jobs in batches; also strict ordering is not guaranteed (skipped rows reappear later), so it is not a FIFO guarantee. Delivery is at-least-once: make jobs idempotent. (README 11, Lab 8.)

</details>

**Q17.** An `ALTER TABLE ... ADD COLUMN` (instant once it has the lock) froze the whole site for 20 seconds. Explain the mechanism and the standard mitigation.

<details><summary>Answer</summary>

The `ALTER` needs an `ACCESS EXCLUSIVE` lock, which conflicts with every other lock mode, including the `ACCESS SHARE` of plain `SELECT`s. A long-running or open transaction that has touched the table holds `ACCESS SHARE` until it ends, so the `ALTER` waits. Meanwhile every new query on the table requests `ACCESS SHARE`, which conflicts with the waiting `ACCESS EXCLUSIVE` request, and queues behind the waiting `ALTER` (lock requests are served in order, to avoid starving it), so the table becomes unavailable until the old transaction finishes, even though the `ALTER` itself would take milliseconds. Mitigation: `SET lock_timeout = '100ms'` (or similar) in the migration session and retry in a loop with a pause so a failed attempt releases the queue immediately; check for old transactions before starting; keep transactions short and set `idle_in_transaction_session_timeout` and `statement_timeout` for reporting roles; and use the online forms (`CREATE INDEX CONCURRENTLY`, `NOT VALID` constraints then `VALIDATE`). Diagnose with `pg_stat_activity` (`wait_event_type = Lock`) and `pg_blocking_pids()`. (README 11, clinic C06.)

</details>

**Q18.** How does Postgres detect a deadlock, which transaction dies, and how do you prevent them in application code?

<details><summary>Answer</summary>

A backend that has waited for a lock longer than `deadlock_timeout` (1 s by default) examines the wait-for graph (who holds the lock it waits for, and what those holders wait for); if it finds a cycle that includes itself, it aborts its own transaction with `ERROR: deadlock detected` (SQLSTATE 40P01) and the others proceed. The victim is the transaction whose timer fires and sees the cycle, usually the longest waiter, not necessarily the cheapest to roll back; transactions merely waiting on the cycle (not part of it) are not victims. Prevention: take locks in a canonical order (sort ids before updating several rows, `ORDER BY id FOR UPDATE`), keep transactions short, avoid mixing row locks with table locks in different orders, use `lock_timeout` where failing fast is better, and always wrap transactional work in a retry loop for 40P01 and 40001. (README 11, Drill 15, Lab 8.)

</details>

### Query processing

**Q19.** You are handed an `EXPLAIN (ANALYZE, BUFFERS)` output. What do you look at first, and in what order?

<details><summary>Answer</summary>

(1) Total `Execution Time` versus `Planning Time` (is it the plan or something else?). (2) The node with the largest actual time exclusive of its children, and its `loops` (multiply per-loop numbers by `loops`). (3) Estimated `rows` versus actual `rows` at every node, from the leaves up: the first node where they diverge by 10x or more is usually the root cause (stale statistics, correlated columns, an unseen value, a generic plan). (4) `Rows Removed by Filter` (a huge number with a tiny result means a missing or unusable index) and `Heap Fetches` on index-only scans (stale visibility map). (5) `Buffers`: `shared read` versus `hit` (cold or warm), pages touched versus rows returned. (6) Sort and hash memory (`Sort Method: external merge Disk`, `Batches: N > 1`) pointing to `work_mem`. Then change one thing and re-measure on the same data. (README 12.4, Lab 9, clinic C01 to C08.)

</details>

**Q20.** The planner's row estimate for a filter on two columns is far too low. Why, and what are your options?

<details><summary>Answer</summary>

The planner assumes predicates on different columns are independent and multiplies their selectivities (`rows x s1 x s2`), so for correlated columns (country and region, city and zip code) the estimate is too small by roughly the inverse of the dependent selectivity. A too-low estimate favors nested loops and index scans that are catastrophic when the real row count is large. Options: `CREATE STATISTICS name (dependencies, ndistinct, mcv) ON col1, col2 FROM tbl` followed by `ANALYZE`, which gives the planner the joint distribution; raise the statistics target for skewed columns; rewrite the query (a single composite predicate, a partial index); and for stale statistics (a new value or a large batch since the last `ANALYZE`) run `ANALYZE` and lower the table's autovacuum analyze threshold. Do not reach for `enable_nestloop = off` as a fix. (README 12.2, Lab 9 task 3, drill 12.)

</details>

**Q21.** When does each of nested loop, hash join and merge join win? What does `work_mem` have to do with it?

<details><summary>Answer</summary>

Nested loop: a small outer side with an index on the inner join key (cost about outer rows x probe cost); the only option for non-equality joins and for returning first rows quickly. Hash join: equality joins where one side (the build side) fits, or mostly fits, in memory; scans each input once; cost is roughly linear in the sum of the sizes; wins when the outer side is large (the break-even in Drill 14 is a few thousand outer rows for a 20 M-row inner table). Merge join: both inputs already sorted on the join key (index order) or the result must be sorted anyway; reads each input once with no hash memory. `work_mem` is the per-node memory budget for sorts and hash tables: when a hash table exceeds it the join splits into batches that spill to disk (`Batches: N > 1`, `Disk: ...` in `EXPLAIN ANALYZE`), and large sorts become external merges; raising it for one query or role helps, raising it globally multiplies by nodes times connections and can exhaust the host. (README 12.3, Lab 9 task 4.)

</details>

**Q22.** Why is `OFFSET` pagination slow and inconsistent, and what replaces it? What do you give up?

<details><summary>Answer</summary>

`OFFSET n` has the executor produce and discard the first n rows, so the work is linear in the depth (page 10,000 at 20 rows per page reads 200,000 rows); and if rows are inserted or deleted between page requests, the offsets shift, so rows are repeated or skipped. Keyset (seek) pagination remembers the last row's sort key and asks for rows after it: `WHERE (created_at, id) < ($1, $2) ORDER BY created_at DESC, id DESC LIMIT 20`, backed by an index on `(created_at DESC, id DESC)`; each page is an index range scan costing the same at any depth, and the tie-breaker `id` makes the order total and stable. What you give up: jumping to an arbitrary page number or showing "page 3 of 40" (you can only go next or previous; a total count is a separate, approximate query), and the ordering key must be indexed and unique when combined. (README 16, Lab 10 part A, clinic C05.)

</details>

---

## Part 2: interview-style prompts

Answer each aloud in 8 to 12 minutes, drawing the key picture on paper as you go. Have someone score you with the rubric, or record yourself and score honestly afterwards.

### Rubric (use for every prompt)

Each dimension is scored 0 to 4; total 24 points.

| Dimension | 0 | 1 | 2 | 3 | 4 |
|---|---|---|---|---|---|
| Correctness | Mostly wrong or confused | Major errors | Right outline, several errors | Mostly right, minor errors | Correct throughout; corrects its own slips |
| Mechanism depth | Names features only | One layer deep | Names mechanisms (WAL, MVCC) without explaining | Explains the mechanisms and their interaction | Explains and predicts behavior in failure cases not asked about |
| Numbers | None | Orders of magnitude unlabeled | Some numbers, unsupported | Right orders of magnitude with units and assumptions | Derives numbers (fanout, WAL rate, pool size) and states what would change them |
| Trade-offs and alternatives | One answer, no alternatives | Alternatives named, not compared | Compared qualitatively | Compared with criteria tied to the scenario | Compared with measurements or arithmetic, with a revisit trigger |
| Failure modes | Not mentioned | Generic ("it might fail") | One concrete failure | Several concrete failures and how to detect them | Failures ranked by likelihood and blast radius, with mitigations |
| Communication | Disorganized | Rambling, jargon unexplained | Understandable, unstructured | Structured, defines terms, checks understanding | Structured, concise, adapts to the interviewer, ends with a summary and open risks |

Interpretation: 20 to 24 is a strong senior performance; 15 to 19 is solid with gaps (name them and drill them); 10 to 14 means study the cited sections and retry in a week; below 10, repeat the corresponding labs. Penalize (subtract a point from Correctness) each of: claiming `REPEATABLE READ` is serializable in Postgres, treating `fsync` as free, proposing an index without discussing its write cost, "add more connections", and quoting O(log N) without fanout.

### Prompt 1: "Walk me through what happens between `COMMIT` and the client seeing OK, and what survives a power loss at each step."

<details><summary>What a strong answer covers</summary>

* The commit record is appended to the WAL buffer (in memory); the backend then waits for the WAL flush up to that LSN (`synchronous_commit = on`): a `write` into the OS cache and an `fdatasync` of the WAL file. Only after the flush returns is OK sent. If synchronous replication is configured, the backend also waits for the standby's acknowledgement (what it waits for depends on the level: written, flushed or applied).
* What survives power loss at each step: before the flush returns, nothing is guaranteed (the commit may or may not be on disk and the client has not been told); after it returns, the commit survives, assuming the disk obeys flush (PLP caches, no lying VM layers; fsync errors are fatal). Data pages need not be on disk: redo from the WAL restores them. With `synchronous_commit = off`, the OK is sent before the flush: a window of about three times `wal_writer_delay` can be lost, with no corruption. With `fsync = off`, anything can be lost and the cluster can be corrupted.
* Group commit: concurrent committers share a flush, so throughput is not limited to `1 / fsync latency` with many clients; the latency of one commit is one to two flush times. Numbers: fsync 0.1 to 1 ms NVMe, 2 to 10 ms cheaper SSDs, 5 to 10 ms HDD.
* Torn writes: WAL records carry checksums, replay stops at the first invalid record; full-page images after a checkpoint protect data pages from being half-written.
* What "durable" does not cover: disk loss (needs replication or backups), logical errors (needs PITR), a replica that is behind (RPO of async replication).
* Good extras: the directory `fsync` when creating files, macOS `F_FULLFSYNC`, fsyncgate, how you would test it (`kill -9` versus power-loss emulation, Lab 3 and project Part B).

Red flags: "the data is written to disk at commit" (the data pages are not), "`fsync` makes it durable" without the disk-cache caveat, no mention of group commit, no distinction between process crash and power loss.

</details>

### Prompt 2: "Two users try to book the last seat. Show me three ways to prevent a double booking and the failure mode of each."

<details><summary>What a strong answer covers</summary>

* Start from the invariant ("at most one booking per seat per show") and where it can be declared. (1) A unique constraint on `(show_id, seat_id)` (or an exclusion constraint for ranges): the database rejects the second insert with a unique violation, whatever the isolation level; failure mode: the loser gets an error that the app must translate into "seat taken", and the design only works if the seat is a row you insert into rather than a counter you decrement. (2) Pessimistic locking: `SELECT ... FROM seats WHERE id = $1 FOR UPDATE` (or `UPDATE seats SET holder = $user WHERE id = $1 AND holder IS NULL` and check the row count: the guarded update re-checks its predicate after waiting for the lock under READ COMMITTED); failure modes: lock waits on hot rows, deadlocks if multiple seats are locked in different orders (lock in sorted order), and a transaction held open during payment pinning the lock (use a hold with an expiry instead of keeping the transaction open across a network call). (3) Optimistic concurrency / SERIALIZABLE: a version column checked in the `WHERE` clause (`UPDATE ... WHERE id = $1 AND version = $2`, zero rows means someone else won) or running the booking at SERIALIZABLE with retries on 40001; failure modes: retry storms under contention, and the application must be correct about retries (idempotency).
* Also mention: a seat-hold pattern (a short reservation with TTL, then confirm after payment); an application-level lock or queue per show (a single writer) and its availability cost; why `SELECT` then `INSERT` at READ COMMITTED is the write-skew trap; idempotency keys for client retries.
* Numbers: expected contention (how many concurrent attempts per seat in a flash sale), per-row lock hold time of a few milliseconds, retry budget.

Red flags: relying on an application-side check ("if available then book") without a database guarantee; claiming REPEATABLE READ prevents it in Postgres for insert-based designs; holding a transaction across the payment call.

</details>

### Prompt 3: "This query got 100x slower last night and there was no deploy. What are your first five steps?"

<details><summary>What a strong answer covers</summary>

* (1) Is it the database at all? Check app and network latency and the pooler queue; compare `pg_stat_statements` mean and total time for the statement before and after (one query, or everything?). (2) Waiting or working: `pg_stat_activity` wait events (`Lock`, `IO`, `LWLock`, `Client`) and `pg_blocking_pids()`; a lock queue behind a migration or a long transaction looks like "slow query" from the outside. (3) Get the plan with `EXPLAIN (ANALYZE, BUFFERS)` on realistic parameters and compare with the previous plan (an `auto_explain` log or a saved baseline); look for the first node where estimate and actual diverge. (4) Ask what changed without a deploy: data volume or distribution (a batch load, a new value, stale statistics, `n_mod_since_analyze`), autovacuum disabled or lagging (bloat, visibility map stale so index-only scans do heap fetches), a long transaction holding the horizon, plan cache switching to a generic plan after the fifth execution, an index dropped or invalid, a replica or storage change (cold cache after a restart or failover, noisy neighbor), the clock (a date-based predicate crossed a boundary). (5) Fix the cause, change one thing, re-measure on the same data: `ANALYZE`, an index, a rewrite, a statistics target, a setting, and write down the guard (alert on `n_mod_since_analyze`, on dead tuples, on lock waits, on plan changes).
* Numbers: what 100x means in buffers (a seq scan of 220,000 pages versus 10 pages); how big a batch must be to evade the analyze threshold (10 percent of the table by default).
* Good extras: reproduce on a copy, check the same query through the pooler (prepared statements), `pg_stat_user_tables` and `pg_stat_user_indexes`, compare cold versus warm.

Red flags: "add an index" as step one; tuning memory settings blindly; restarting the database; looking at average latency only.

</details>

### Prompt 4: "You are choosing the storage layer for a metrics pipeline that ingests 50,000 points per second and serves dashboards over the last 24 hours. B-tree database, LSM store, or something else? Justify with numbers."

<details><summary>What a strong answer covers</summary>

* Workload facts first: 50,000 points/s x about 40 bytes (timestamp, series id, value, tags by reference) = 2 MB/s of user data, about 4.3 billion points per day, about 170 GB per day uncompressed; reads are time-range scans of recent data per series; deletes by age (retention); updates essentially never. Ask about durability tolerance and query shapes.
* B-tree on a single Postgres: random inserts into a series-id index are the problem (page splits, random I/O, full-page images after each checkpoint); but with a time-ordered key and batching (`COPY`, multi-row inserts), time partitioning (daily partitions: retention is `DROP`, indexes stay small and cached), BRIN on time, and `synchronous_commit = off` per role if loss of a few hundred milliseconds is acceptable, 50,000 rows/s of narrow rows is within reach of one good node; discuss WAL volume (rows plus index entries, tens of MB/s) and vacuum behavior on append-only partitions.
* LSM store: sequential writes, high ingest at low write cost per byte of user data; compaction debt and write amplification (state which strategy: time-window or tiered compaction fits time series and makes retention a file drop); Bloom filters help point lookups but dashboards are range scans per series, so key design (series id, then time) matters; space amplification during compaction.
* Something else: a purpose-built time-series or column store with compression (delta-of-delta encodings; 10x or better), downsampling and rollups for the 24-hour dashboards, and a queue in front to absorb bursts.
* Decision with criteria: ingestion headroom (2x peak), query latency for the dashboards, operational simplicity, retention cost, and what the team already runs. State what would change your mind (cardinality explosion of series, 10x ingest, longer query windows).
* Numbers they should derive: bytes per day, WAL per second, index size per day (rows x entry size), number of partitions, write amplification and disk bandwidth for the LSM option (Drill 2).

Red flags: "LSM is faster for writes" with no compaction cost; ignoring retention; no estimate of daily volume; choosing a technology before stating the query patterns.

</details>

---

## What to do with your score

* Part 1: any question you could not answer is a gap. Note the section and lab. Revisit it, then reanswer from memory in a week.
* Part 2: record your lowest rubric dimension across the four prompts. That is the skill to drill next: numbers (redo Drills 1, 4 and 18), failure modes (redo the clinic postmortem table), trade-offs (write the missing comparison with measurements), or communication (answer again in half the time).
