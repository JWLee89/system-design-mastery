# Module 04 labs: databases deep dive

Eleven labs, one per row of the lab map in `README.md` section 19. Do them in order; later labs reuse the
tables from Lab 1. Every lab has a falsifiable expectation and a "Break it" step. Numbers marked
**(hardware-dependent)** will differ on your machine: record your own, and treat the *shape* (ratio, ordering,
direction) as the thing being tested. If your measurement contradicts a stated shape, that is a finding:
find out why before moving on.

Languages: nothing here requires a programming language. Where you must write something, it is specified as
SQL, shell, files or observable behaviour.

## Common setup (do once per terminal)

Run everything from the repository root. Build the toolbox once: `(cd tools && cargo build --release)`.

```sh
export SDM="$PWD/tools/target/release/sdm"
export COMPOSE="docker compose -f infra/compose/postgres.yml"
pg()  { $COMPOSE exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }   # scripted: reads stdin
pgi() { $COMPOSE exec postgres psql -U app -d app "$@"; }                         # interactive (one per terminal)
putf() { $COMPOSE exec -T postgres sh -c "cat > /tmp/$1"; }                       # putf name.sql <<'EOF' ... EOF
# per-transaction latency percentiles from `pgbench -l --log-prefix=/tmp/lg -R <rate>` logs (open loop):
lat() { $COMPOSE exec -T postgres sh -c 'cat /tmp/lg.*; rm -f /tmp/lg.*' \
        | awk '$3 != "failed" { printf "%.3f\n", ($3 + (NF >= 7 ? $7 : 0)) / 1000 }' | $SDM util histogram -; }
```

`pgbench` and `psql` run inside the container, so the host needs only Docker. `lat` reports
`latency = service time + schedule lag` in milliseconds, measured from the *intended* start (this is the
open-loop, coordinated-omission-safe number; it requires `-R`). `sdm load sql` does not exist; `pgbench` is the
SQL load generator for the whole module.

### Data volume guidance

| Path | `orders` | `users` | `order_items` | Heap size of `orders` | Load time (approx., hardware-dependent) | Use for |
|---|---|---|---|---|---|---|
| Quick | 1 M | 100 k | about 3 M | 60-95 MB | 10-40 s | all concepts except cache-eviction and big-index effects |
| Full | 20 M | 2 M | about 60 M (or load only the first 2 M orders' items, about 6 M rows) | 1.4-1.9 GB | 4-15 min | Labs 2, 5, 9, and the project |
| Stretch | 100 M | 10 M | skip `order_items` | 7-9 GB | 30-90 min; needs 30 GB free Docker disk | Lab 9 plan flips; backups |

Choose once and record it. Variables used below:

```sh
# Quick path                                              # Full path
N_USERS=100k;  N_ORDERS=1m;  N_ITEM_ORDERS=1m;   # N_USERS=2m;  N_ORDERS=20m;  N_ITEM_ORDERS=2m;
N_EVENTS=1m;                                     # N_EVENTS=20m;
# Seeds are fixed so every learner gets identical rows:
#   users 101, orders 102, order-items 103, products 104, events 105, orders_big 112
```

Free the ports between labs: only one stack that publishes 5432 may run at a time. `docker compose -f
infra/compose/postgres.yml down -v` deletes the data volume (you will have to reload); use `stop` instead of
`down -v` if you want to keep your loaded tables.

---

## Lab 1: Load millions of rows, then look at the bytes

**Goal.** Compare bulk-load methods, predict the on-disk size of a table before measuring it, and read a heap
page with your own eyes.

**Prerequisites.** Postgres stack up; toolbox built.

```sh
$COMPOSE up -d
until $COMPOSE exec -T postgres pg_isready -U app -d app; do sleep 1; done
pg -c "CREATE EXTENSION IF NOT EXISTS pageinspect;"
pg <<'SQL'
CREATE TABLE users (id bigint, username text, email text, country text, plan text,
                    created_at timestamptz, last_login_at timestamptz, is_active boolean);
CREATE TABLE products (id bigint, sku text, title text, category text, price_cents bigint,
                       currency text, stock integer, created_at timestamptz);
CREATE TABLE orders (id bigint, user_id bigint, status text, total_cents bigint, currency text,
                     created_at timestamptz);
CREATE TABLE order_items (order_id bigint, line_no integer, product_id bigint, quantity integer,
                          unit_price_cents bigint);
SQL
```

Tables have no keys yet on purpose (task 5 adds them).

**Tasks.**

1. Write down, before loading, your estimate of bytes per row and total heap size of `orders` at your chosen
   volume (use README 3.1 and 3.3: 24-byte tuple header, 4-byte line pointer, alignment, 8168 usable bytes per
   page). Commit to numbers in a notes file.
2. Load with `COPY` and time it (repeat the same pattern for the other tables):
   ```sh
   time ( $SDM gen orders --count $N_ORDERS --seed 102 --users $N_USERS --user-skew zipf:1.1 --header \
     | pg -c "\copy orders FROM STDIN WITH (FORMAT csv, HEADER true)" )
   time ( $SDM gen users --count $N_USERS --seed 101 --header \
     | pg -c "\copy users FROM STDIN WITH (FORMAT csv, HEADER true)" )
   time ( $SDM gen products --count 100k --seed 104 --header \
     | pg -c "\copy products FROM STDIN WITH (FORMAT csv, HEADER true)" )
   time ( $SDM gen order-items --orders $N_ITEM_ORDERS --products 100k --items-per-order mean:3 --seed 103 --header \
     | pg -c "\copy order_items FROM STDIN WITH (FORMAT csv, HEADER true)" )
   ```
   (`N_ITEM_ORDERS` keeps the item table near 3-6 M rows: items exist only for orders 1 to `N_ITEM_ORDERS`.)
3. Load the same 1 M orders a second way, as batched `INSERT` statements (the generator emits 1,000 rows per
   statement), into a copy of the table:
   ```sh
   pg -c "CREATE TABLE orders_ins (LIKE orders)"
   time ( $SDM gen orders --count 1m --seed 102 --users $N_USERS --user-skew zipf:1.1 \
            --format sql --table orders_ins | pg -q )
   ```
4. Measure sizes and compare with your estimate:
   ```sql
   ANALYZE orders;
   SELECT pg_relation_size('orders')                                  AS heap_bytes,
          pg_size_pretty(pg_relation_size('orders'))                  AS heap,
          pg_relation_size('orders') / count(*)                       AS bytes_per_row,
          (SELECT relpages FROM pg_class WHERE relname = 'orders')    AS relpages,
          count(*) / (SELECT relpages FROM pg_class WHERE relname = 'orders') AS rows_per_page
   FROM orders;
   ```
5. Add the primary key after the load and time it; then rebuild the load with the key in place and compare:
   ```sql
   \timing on
   ALTER TABLE orders ADD PRIMARY KEY (id);
   CREATE TABLE orders_pk (LIKE orders);
   ALTER TABLE orders_pk ADD PRIMARY KEY (id);
   ```
   ```sh
   time ( $SDM gen orders --count 1m --seed 102 --users $N_USERS --user-skew zipf:1.1 --header \
     | pg -c "\copy orders_pk FROM STDIN WITH (FORMAT csv, HEADER true)" )
   ```
   Compare "load with the PK in place" against "load without a key, then `ALTER ... ADD PRIMARY KEY`" for the
   same 1 M rows (on the full path, load a 1 M slice into a keyless table for the second timing).
6. Read a page. Show the page header and the first tuples, and count tuples on page 0:
   ```sql
   SELECT lower, upper, special, pagesize FROM page_header(get_raw_page('orders', 0));
   SELECT lp, lp_off, lp_len, t_xmin, t_xmax, t_ctid, t_hoff
   FROM heap_page_items(get_raw_page('orders', 0)) LIMIT 5;
   SELECT count(*) AS tuples_on_page0 FROM heap_page_items(get_raw_page('orders', 0));
   ```
   Verify `t_hoff = 24`, `upper - lower` is the free space, and tuples grow down from `special`.
7. Column-order experiment (1 M rows; the data is identical, only the declared order differs):
   ```sql
   CREATE TABLE t_bad  (a smallint, b bigint, c smallint, d bigint, e smallint);
   CREATE TABLE t_good (b bigint, d bigint, a smallint, c smallint, e smallint);
   INSERT INTO t_bad  SELECT 1, i, 2, i, 3 FROM generate_series(1, 1000000) i;
   INSERT INTO t_good SELECT i, i, 1, 2, 3 FROM generate_series(1, 1000000) i;
   SELECT 't_bad' AS t, pg_size_pretty(pg_relation_size('t_bad')) UNION ALL
   SELECT 't_good', pg_size_pretty(pg_relation_size('t_good'));
   ```

**What to measure.** `load_rows_per_s` for COPY and for batched INSERT; `bytes_per_row`; `rows_per_page`;
`pk_build_s`; `size_bad_vs_good`.

**Expected observations.**

* COPY beats 1,000-row batched INSERT by roughly 1.5-5x **(hardware-dependent)**; COPY is typically 100-500 k
  rows/s into an unindexed table in Docker. (Single-row autocommit INSERTs would be another 10x or more
  slower; README section 16 quotes 10-50x for COPY versus single-row inserts.)
* `orders` costs about 75-95 bytes per row and 85-110 rows per page; 1 M rows is 60-90 MiB and 20 M rows is
  1.4-1.9 GB. `t_hoff` is 24 and `lp_len` of an `orders` tuple is about 68-84.
* Loading with the PK in place is slower than load-then-index (typically 1.3-3x) because each insert descends
  the B-tree, while `ADD PRIMARY KEY` sorts once. The ordering of the two is the falsifiable part.
* `t_bad` is about 65 MiB and `t_good` about 50 MiB for 1 M rows: 120 versus 157 rows per page (verified
  expectation: tuple lengths 64 versus 48 bytes after padding). Same data, 30 % smaller, free.

**Break it.** Feed a corrupt file: 200,000 good rows then one malformed line.
```sh
pg -c "CREATE TABLE orders_bad (LIKE orders)"
( $SDM gen orders --count 200k --seed 99 --users 10k --header; echo "oops,not,enough" ) \
  | pg -c "\copy orders_bad FROM STDIN WITH (FORMAT csv, HEADER true)"        # fails: expected
pg -c "SELECT count(*) FROM orders_bad"
pg -c "SELECT pg_size_pretty(pg_relation_size('orders_bad')) AS size, (SELECT n_dead_tup FROM pg_stat_user_tables WHERE relname = 'orders_bad') AS dead"
pg -c "VACUUM (VERBOSE) orders_bad"
```
Observe: zero visible rows, yet the file on disk is megabytes and the stats show
about 200,000 dead tuples: an aborted transaction leaves its versions in the heap. `VACUUM` gives the space
back here only because the whole tail is empty.

**Reflection.**

1. Why did a failed COPY write 200,000 tuples that nobody can see? Where in Postgres is "rollback" paid for,
   and why is it O(1)? (README 4.3.)
2. Your estimate versus measurement: which term did you get wrong (alignment, header, variable-width text)?
3. At 20 M rows, what does a 16-byte-per-row saving from column ordering buy you in buffer-pool terms?
4. When would you *keep* the PK during the load anyway?

**Cleanup.** `pg -c "DROP TABLE t_bad, t_good, orders_bad, orders_pk, orders_ins"`. Keep `users`,
`products`, `orders`, `order_items` for the later labs.

---

## Lab 2: The buffer pool: cold versus warm, and the scan ring

**Goal.** Quantify cold versus warm access, watch `shared_buffers` contents with `pg_buffercache`, prove that a
big sequential scan cannot flush the pool, and then flush it on purpose.

**Prerequisites.** Lab 1 done. The stack has `shared_buffers=256MB` (about 32,768 pages), so you need a table
larger than about 600 MB to see eviction: build one regardless of path.

```sh
pg -c "CREATE EXTENSION IF NOT EXISTS pg_buffercache" -c "CREATE EXTENSION IF NOT EXISTS pg_prewarm"
pg -c "CREATE TABLE orders_big (LIKE orders)"
$SDM gen orders --count 8m --seed 112 --users 1m --user-skew zipf:1.1 --header \
  | pg -c "\copy orders_big FROM STDIN WITH (FORMAT csv, HEADER true)"
pg -c "ALTER TABLE orders_big ADD PRIMARY KEY (id)" -c "ANALYZE orders_big" \
   -c "SELECT pg_size_pretty(pg_relation_size('orders_big')) AS heap, pg_size_pretty(pg_relation_size('orders_big_pkey')) AS pk"
```

A buffer-contents query you will reuse:

```sql
SELECT c.relname, count(*) AS buffers, pg_size_pretty(count(*) * 8192) AS size, round(avg(b.usagecount), 2) AS avg_usage
FROM pg_buffercache b
JOIN pg_class c ON b.relfilenode = pg_relation_filenode(c.oid)
 AND b.reldatabase = (SELECT oid FROM pg_database WHERE datname = current_database())
GROUP BY 1 ORDER BY 2 DESC LIMIT 6;
```

**Tasks.**

1. Cold point lookup. Empty `shared_buffers` by restarting, then run the same lookup twice:
   ```sh
   $COMPOSE restart postgres; until $COMPOSE exec -T postgres pg_isready -U app -d app; do sleep 1; done
   pg -c "EXPLAIN (ANALYZE, BUFFERS, SETTINGS) SELECT * FROM orders_big WHERE id = 4242424" \
      -c "EXPLAIN (ANALYZE, BUFFERS) SELECT * FROM orders_big WHERE id = 4242424"
   ```
   Record `Buffers: shared hit/read`, `I/O Timings: shared read=` (the stack sets `track_io_timing=on`) and
   `Execution Time` for the first and second run. Note: a restart empties Postgres's buffers, not the Docker
   VM's OS page cache, so "cold" here means "cold in `shared_buffers`"; `read` pages may still be served from the
   OS cache at 10-50 us instead of a device at 100 us or more.
2. Sequential scan and the ring buffer. After another restart:
   ```sh
   pg -c "SET max_parallel_workers_per_gather = 0; SELECT count(*) FROM orders_big WHERE total_cents > 0" 
   ```
   (run the buffer-contents query in a separate `pg` call, because `SET` lasts only for one session). Count the
   buffers of `orders_big`. Table size is about 600 MB; the ring is 256 KB.
3. Build a hot set and measure the hit ratio with Zipfian lookups (about 1 M distinct hot-ish ids):
   ```sh
   putf zl.sql <<'EOF'
   \set id random_zipfian(1, 8000000, 1.1)
   SELECT total_cents FROM orders_big WHERE id = :id;
   EOF
   pg -c "SELECT pg_stat_reset()" > /dev/null
   $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/zl.sql -c 8 -j 4 -T 20 -P 5
   pg -c "SELECT blks_hit, blks_read, round(100.0 * blks_hit / (blks_hit + blks_read), 2) AS hit_pct FROM pg_stat_database WHERE datname = 'app'"
   ```
   Then run the buffer-contents query: the index `orders_big_pkey` and the hot heap pages should dominate.
4. Latency of the warm hot set at a fixed open-loop rate; record p50, p99:
   ```sh
   $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/zl.sql -c 8 -j 4 -T 30 -R 3000 -l --log-prefix=/tmp/lg > /dev/null
   lat
   ```
5. Compute expected mean latency from your measured hit ratio h with `h x 0.1 us + (1 - h) x 100 us` (README
   3.2) and compare with the order of magnitude you observed (queries add parse, network and executor overhead,
   so expect a floor of about 0.1-0.3 ms per statement in this setup).

**What to measure.** `shared hit` versus `read` pages and `I/O Timings` for cold and warm runs;
`buffers_of_orders_big_after_seqscan`; `hit_pct`; p50/p99 of the warm hot set (`lat`).

**Expected observations.**

* The warm repeat is 5-100x faster in `Execution Time` than the cold run, and shows `shared hit` where the
  cold run showed `shared read` (the exact ratio is **hardware-dependent**; with a warm OS cache it is at the
  low end). A cold PK lookup touches about 3-4 pages (3 index levels plus 1 heap page).
* After a sequential scan of a 600 MB table, `orders_big` occupies only tens to a few hundred buffers
  (the ring is about 32 buffers; leftover buffers come from the catalog and the earlier lookups), not 76,000.
* With Zipf s=1.1 over 8 M ids the hit ratio is high (typically 95-99.9 %) and warm p99 is under about 2 ms at
  3,000 req/s on a laptop **(hardware-dependent)**.

**Break it.** Evict the working set on purpose with an operation that does not use a ring:
```sh
# terminal A: steady hot-set load, open loop, 60 s
$COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/zl.sql -c 8 -j 4 -T 60 -R 3000 -P 5 -l --log-prefix=/tmp/lg
# terminal B, after about 20 s: stream the whole table through the pool
pg -c "SELECT pg_prewarm('orders_big')"
```
Watch the `-P 5` per-interval latency and `lat`: after the prewarm, hot pages are replaced by whatever was loaded
last, so the hit ratio drops and p99 rises for a while. Then run the buffer-contents query to see which pages
won.

**Reflection.**

1. Why does `pg_prewarm` evict a hot set while `SELECT count(*)` does not? What design problem does the ring
   buffer solve, and what does InnoDB use instead (README 3.2)?
2. Your cold run still looked fast. What layer is hiding the disk, and how would you measure true cold reads
   on real hardware?
3. How would you size `shared_buffers` for this workload? What is the cost of making it 75 % of RAM
   (double buffering, README 3.2)?

**Cleanup.** `pg -c "DROP TABLE orders_big"` (keep it if you plan to repeat the experiment).

---

## Lab 3: Crash recovery with `kill -9`

**Goal.** Prove that acknowledged commits survive an unclean shutdown, measure recovery time against the
amount of WAL to replay, read the recovery log, then deliberately damage the WAL and see what breaks.

**Prerequisites.** Lab 1 done (`orders` loaded). Settings that let WAL accumulate between checkpoints:

```sh
pg -c "ALTER SYSTEM SET checkpoint_timeout = '30min'" -c "ALTER SYSTEM SET max_wal_size = '16GB'" \
   -c "ALTER SYSTEM SET log_checkpoints = on" -c "SELECT pg_reload_conf()"
pg <<'SQL'
CREATE TABLE ledger (id bigint PRIMARY KEY, note text NOT NULL);
CREATE TABLE bulk (id int, v text);
SQL
putf bulk.sql <<'EOF'
INSERT INTO bulk SELECT g, md5(g::text) FROM generate_series(1, 200) g;
EOF
```

**Tasks.**

1. Take the "before" fingerprint of a static table. It must be exported the same way before and after:
   ```sh
   pg -c "\copy (SELECT * FROM orders WHERE id <= 1000000 ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/orders_before.csv
   $SDM util checksum /tmp/orders_before.csv
   ```
2. Start a **writer** that records only acknowledged commits: it inserts one row per transaction and appends
   the id to a local file *after* the commit returned. (Any language works; this is the shell version.)
   ```sh
   pg -c "CHECKPOINT"
   rm -f acked.txt
   ( i=0; while true; do i=$((i+1));
       if $COMPOSE exec -T postgres psql -U app -d app -qAtc "INSERT INTO ledger(id, note) VALUES ($i, 'row $i')" >/dev/null 2>&1
       then echo $i >> acked.txt; else break; fi; done ) &
   WRITER=$!
   ```
   It commits roughly 5-15 rows per second **(hardware-dependent)**: that is fine.
3. Generate WAL in the background (8 clients, 200 rows per transaction; expect hundreds of MB of WAL within
   30 s):
   ```sh
   $COMPOSE exec -d postgres pgbench -U app -d app -n -f /tmp/bulk.sql -c 8 -j 2 -T 120
   sleep 30
   ```
4. Record how much WAL recovery must replay, and the WAL file and offset (needed for the break step):
   ```sh
   pg -qAtc "SELECT redo_lsn, pg_current_wal_lsn(), pg_size_pretty(pg_current_wal_lsn() - redo_lsn) FROM pg_control_checkpoint()"
   pg -qAtc "SELECT * FROM pg_walfile_name_offset(pg_current_wal_lsn())"
   ```
5. Kill the postmaster without any chance to clean up, and restart:
   ```sh
   docker kill --signal=KILL sdm-postgres; wait $WRITER; wc -l acked.txt
   docker start sdm-postgres
   until $COMPOSE exec -T postgres pg_isready -U app -d app; do sleep 0.5; done
   docker logs --since 2m sdm-postgres 2>&1 | grep -E "not properly shut down|redo starts|redo done|ready to accept|checkpoint complete"
   ```
   Recovery time is the gap between `redo starts at` and `redo done at` (plus the end-of-recovery checkpoint).
6. Verify the durability contract: no acknowledged id may be missing; at most one *unacknowledged* row may
   exist (a commit that landed just before the kill, whose reply never reached the client).
   ```sh
   pg -qAtc "COPY (SELECT id FROM ledger) TO STDOUT" | sort > present.txt
   sort acked.txt > acked.sorted
   echo "acked but missing (must be 0): $(comm -23 acked.sorted present.txt | wc -l)"
   echo "present but not acked (0 or 1):  $(comm -13 acked.sorted present.txt | wc -l)"
   pg -c "\copy (SELECT * FROM orders WHERE id <= 1000000 ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/orders_after.csv
   $SDM util checksum /tmp/orders_after.csv     # must equal the "before" value
   ```
7. Recovery time versus WAL volume: repeat steps 2-6 with the generator running for 10 s, 30 s and 60 s
   (a fresh `CHECKPOINT` first each time) and fill this table:

   | WAL since checkpoint (MB) | Recovery (redo starts to redo done, s) | Replay rate (MB/s) |
   |---|---|---|

**What to measure.** `acked_missing` (must be 0), `unacked_present` (0 or 1), `wal_since_checkpoint_mb`,
`redo_seconds`, `replay_mb_per_s`, orders checksum equality.

**Expected observations.**

* `acked_missing = 0` every time. The checksum of the static table is unchanged.
* The log shows `database system was not properly shut down; automatic recovery in progress`, then
  `redo starts at X`, then `redo done at Y`, then a checkpoint. `Y - X` is approximately the WAL volume you
  measured in task 4.
* Recovery time grows about linearly with WAL volume. Replay rates of 50-300 MB/s are typical
  **(hardware-dependent; a development run replayed about 720 MB in about 4 s, roughly 180 MB/s)**, so 10 GB of WAL
  would take about 30-200 s. This is why `max_wal_size` and `checkpoint_timeout` are RTO knobs.

**Break it.** Damage the log, then recover.

1. Repeat steps 2-5 up to and including the kill, but in step 4 note `FILE` and `OFFSET` from `pg_walfile_name_offset`.
2. Before restarting, zero 64 KB in the middle of the *written* part of that WAL segment using a helper
   container on the same volume (`sdm-postgres_pgdata` is the volume name the Compose project creates):
   ```sh
   FILE=000000010000000000000034; OFFSET=9258824          # use YOUR values from step 4
   docker run --rm -v sdm-postgres_pgdata:/v postgres:16 sh -c \
     "dd if=/dev/zero of=/v/pg_wal/$FILE bs=1 seek=$((OFFSET/2)) count=65536 conv=notrunc 2>/dev/null; echo damaged"
   docker start sdm-postgres; sleep 5; docker logs --since 1m sdm-postgres 2>&1 | tail -15
   ```
3. Run the verification from task 6 again.

Observe one of two outcomes: recovery stops early at the first invalid record (log lines such as `invalid
magic number` or `invalid record length`), the server opens, and `acked_missing` is now **greater than 0**
(every commit after the damage is gone, and nothing told the client); or recovery fails with a `PANIC`. Either
is the lesson: the WAL is the truth, a record checksum can only *detect* damage, and detection is not repair.
A torn tail from a crash is the benign version of this (README 4.4); this is the malign one, and it is why
backups and replicas exist.

**Reflection.**

1. Which on-disk write made the commit durable: the heap page, the index page or the WAL record? Show the
   evidence from your run (what had *not* been written to the data files when you killed the server).
2. Why can one extra unacknowledged row exist, and why can there never be a missing acknowledged one?
3. `kill -9` of the process tests the database's logic. What would an OS or power failure add that this lab
   cannot reproduce (README 4.4: volatile write caches, `fsync` lies)?
4. Choose `checkpoint_timeout` and `max_wal_size` for an RTO of 30 s given your measured replay rate.

**Cleanup.**
```sh
pg -c "ALTER SYSTEM RESET checkpoint_timeout" -c "ALTER SYSTEM RESET max_wal_size" -c "ALTER SYSTEM RESET log_checkpoints" -c "SELECT pg_reload_conf()"
pg -c "DROP TABLE bulk, ledger"; rm -f acked.txt acked.sorted present.txt /tmp/orders_before.csv /tmp/orders_after.csv
```
If the break step left the cluster unstartable, `docker compose -f infra/compose/postgres.yml down -v` and reload
(Lab 1).

---

## Lab 4: Durability knobs: `synchronous_commit`, `fsync`, `wal_sync_method`, `commit_delay`

**Goal.** Put numbers on the cost of durability, see group commit working, and observe the one thing
`synchronous_commit = off` costs you: acknowledged commits that vanish.

**Prerequisites.** Stack up. A scratch database (this lab does not touch your Lab 1 tables):

```sh
pg -c "CREATE DATABASE bench"
$COMPOSE exec -T postgres pgbench -U app -i -s 20 bench          # 2 M accounts, about 300 MB, about 20-60 s
bench() {  # usage: bench "<PGOPTIONS>" <clients> <seconds>
  local j=4; [ "$2" -lt 4 ] && j=1
  $COMPOSE exec -T -e PGOPTIONS="$1" postgres pgbench -U app -d bench -N -M prepared -c "$2" -j $j -T "$3" \
    | grep -E 'tps|latency average'; }
```
(`-N` is the "simple update" script: one `INSERT` into `pgbench_history` plus one `UPDATE` of an account, so
each transaction forces one WAL flush at commit.)

**Tasks.**

1. Measure the device: `$COMPOSE exec -T postgres sh -c 'pg_test_fsync -s 2 -f /var/lib/postgresql/data/fsync.test'`
   and note `fdatasync` microseconds per operation (this is `fsync_latency`). Delete the test file afterwards.
2. One client, serial commits, three settings:
   ```sh
   bench "-c synchronous_commit=on"  1 20
   bench "-c synchronous_commit=off" 1 20
   bench "-c synchronous_commit=local" 1 20
   ```
3. Group commit: repeat `on` and `off` with 16 and 64 clients (`bench "-c synchronous_commit=on" 16 20`, etc.).
4. `commit_delay`: `bench "-c synchronous_commit=on -c commit_delay=1000 -c commit_siblings=5" 16 20` and with
   `commit_delay=5000`.
5. `wal_sync_method`: cycle through the methods `pg_test_fsync` ranks (on Linux: `fdatasync`, `fsync`,
   `open_datasync`, `open_sync`):
   ```sh
   for m in fdatasync open_datasync fsync; do
     pg -c "ALTER SYSTEM SET wal_sync_method = $m" -c "SELECT pg_reload_conf()" > /dev/null
     echo "== $m"; bench "-c synchronous_commit=on" 16 15
   done
   pg -c "ALTER SYSTEM RESET wal_sync_method" -c "SELECT pg_reload_conf()"
   ```
6. `fsync = off` (throwaway data only), then restore it:
   ```sh
   pg -c "ALTER SYSTEM SET fsync = off" -c "SELECT pg_reload_conf()"
   bench "-c synchronous_commit=on" 16 20
   pg -c "ALTER SYSTEM RESET fsync" -c "SELECT pg_reload_conf()"
   ```
7. The loss window. Run four parallel writers (the Lab 3 acknowledged-id writer, each with its own id range and
   session setting), kill -9 after 20 s, restart and count acknowledged rows that are missing. Do it once with
   `synchronous_commit=on` and at least three times with `off`:
   ```sh
   pg -c "CREATE TABLE IF NOT EXISTS ledger2 (id bigint PRIMARY KEY)" -c "TRUNCATE ledger2"
   MODE=off; rm -f ack.*.txt                                   # then MODE=on
   for w in 1 2 3 4; do
     ( i=0; while true; do i=$((i+1)); id=$((w*1000000+i));
         if $COMPOSE exec -T -e PGOPTIONS="-c synchronous_commit=$MODE" postgres psql -U app -d app -qAtc "INSERT INTO ledger2 VALUES ($id)" >/dev/null 2>&1
         then echo $id >> ack.$w.txt; else break; fi; done ) &
   done
   sleep 20; docker kill --signal=KILL sdm-postgres; wait
   docker start sdm-postgres; until $COMPOSE exec -T postgres pg_isready -U app -d app; do sleep 0.5; done
   cat ack.*.txt | sort > acked.sorted; pg -qAtc "COPY (SELECT id FROM ledger2) TO STDOUT" | sort > present.txt
   echo "MODE=$MODE acked=$(wc -l < acked.sorted) lost=$(comm -23 acked.sorted present.txt | wc -l)"
   ```

**What to measure.** `tps` and `latency average` per setting and client count; `fsync_us` from
`pg_test_fsync`; `acked_lost` per mode.

**Expected observations.**

* One client, `on`: latency per transaction is about `fsync_latency + 0.1-0.3 ms` of statement and network cost, so
  `tps` is about `1 / (that)`: on a laptop VM, 700-5,000 tps. `off` is 2-10x faster for one client **(hardware-dependent)**.
  `local` is the same as `on` here (no standby).
* Group commit: going from 1 to 16 to 64 clients with `on` raises `tps` many-fold (typically 3-15x at 16
  clients) while latency per transaction rises only slightly. The gap between `on` and `off` narrows as clients
  increase.
* `commit_delay` rarely helps on fast storage and can hurt at low concurrency (it adds the delay itself).
* `wal_sync_method` differences are within 0-40 % on a fast device and larger on a slow one; the ranking
  should match `pg_test_fsync`.
* `fsync=off` is faster again, and unsafe: the database is allowed to lose or corrupt data on a *power* loss.
* Loss window: `MODE=on` gives `lost=0` always. `MODE=off` gives `lost` of 0 to a few dozen rows
  (approximately `commit rate x 0.2-0.6 s`, since the WAL writer flushes every 200 ms; README 4.4), and
  **no corruption** (the table is intact, only the tail is missing). If you see 0 in `off` mode, repeat; it is
  probabilistic.

**Break it.** Raise the commit rate and repeat the `MODE=off` crash five times, tabulating `acked` and `lost` for each
run: with 16 writers (change `for w in 1 2 3 4` to `for w in $(seq 1 16)`) the commit rate is four times higher, so
the loss should be about four times larger, because `lost` is approximately `commit rate x (0.2 to 0.6 s)`. Fit
that relationship to your five points. Then state, in one paragraph, why this cannot reproduce `fsync=off`
corruption: `kill -9` leaves the OS page cache intact, so unflushed writes still reach disk; only a power cut or a
kernel crash would not. (Never "demonstrate" `fsync=off` corruption by pulling power on a machine you care about.)

**Reflection.**

1. Derive the single-client ceiling from `pg_test_fsync`, then explain why 64 clients exceed it by 10x without
   a faster disk.
2. When is `synchronous_commit=off` the right engineering decision (name two data types), and what must the
   application tolerate?
3. Why does group commit make `commit_delay` mostly unnecessary on modern storage?
4. Where does Docker Desktop's fsync differ from bare metal, and what does that do to your conclusions?

**Cleanup.** `pg -c "DROP DATABASE bench" -c "DROP TABLE IF EXISTS ledger2"; rm -f ack.*.txt acked.sorted present.txt`.

---

## Lab 5: Index experiments: key order, size, covering, partial, BRIN

**Goal.** Measure what indexes cost and buy: random versus ordered keys (size, insert time, WAL), composite
column order, partial and covering indexes, and BRIN's dependence on physical correlation.

**Prerequisites.** Lab 1 tables with the PK on `orders`. Reset statistics views for clean readings:
`pg -c "SELECT pg_stat_reset()"`.

**Tasks.**

1. Random versus time-ordered keys. Quick path `n = 3000000`; full path `n = 10000000` (the random index must
   exceed `shared_buffers` to show the time effect). Both key sets are deterministic.
   ```sh
   pg <<'SQL'
   \set n 3000000
   CREATE TABLE k_seq  (id uuid PRIMARY KEY, payload text);
   CREATE TABLE k_rand (id uuid PRIMARY KEY, payload text);
   SELECT pg_current_wal_lsn() AS lsn0 \gset
   \timing on
   INSERT INTO k_seq  SELECT lpad(to_hex(i), 32, '0')::uuid, 'x' FROM generate_series(1, :n) i;
   \timing off
   SELECT pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), :'lsn0')) AS wal_seq;
   SELECT pg_current_wal_lsn() AS lsn1 \gset
   \timing on
   INSERT INTO k_rand SELECT md5(i::text)::uuid, 'x' FROM generate_series(1, :n) i;
   \timing off
   SELECT pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), :'lsn1')) AS wal_rand;
   SELECT pg_size_pretty(pg_relation_size('k_seq_pkey'))  AS seq_index,
          pg_size_pretty(pg_relation_size('k_rand_pkey')) AS rand_index,
          round(pg_relation_size('k_rand_pkey')::numeric / pg_relation_size('k_seq_pkey'), 2) AS size_ratio;
   CREATE EXTENSION IF NOT EXISTS pageinspect;
   SELECT level AS tree_level_0_based FROM bt_metap('k_seq_pkey');
   SQL
   ```
   Check the depth against the README 5.1 formula (entries of a `uuid` index are about 16 + 8 + 4 bytes).
2. Composite order on `orders`. Time this query before and after each index, using `EXPLAIN (ANALYZE, BUFFERS)`:
   ```sql
   -- user 7 is a heavier-than-average buyer under zipf:1.1; try ids 7, 12345 and a rare one
   SELECT id, total_cents, created_at FROM orders
   WHERE user_id = 7 AND status = 'paid' ORDER BY created_at DESC LIMIT 20;
   ```
   Indexes to try, one at a time (drop the previous one first), recording `pg_relation_size` and the plan:
   `(user_id)`, `(status, user_id)`, `(user_id, status, created_at DESC)`, then the **partial** index
   `(user_id, created_at DESC) WHERE status = 'paid'`, then the **covering** index
   `(user_id, status, created_at DESC) INCLUDE (total_cents)`:
   ```sql
   CREATE INDEX o_u      ON orders (user_id);
   CREATE INDEX o_su     ON orders (status, user_id);
   CREATE INDEX o_usc    ON orders (user_id, status, created_at DESC);
   CREATE INDEX o_paid   ON orders (user_id, created_at DESC) WHERE status = 'paid';
   CREATE INDEX o_usc_i  ON orders (user_id, status, created_at DESC) INCLUDE (total_cents);
   ```
   For the covering index, run `VACUUM orders` first and read `Heap Fetches` in the plan.
3. Lookup latency distribution for the best index. Create the pgbench script and run it open-loop:
   ```sh
   putf look.sql <<'EOF'
   \set uid random_zipfian(1, 100000, 1.1)
   SELECT id, total_cents, created_at FROM orders WHERE user_id = :uid AND status = 'paid' ORDER BY created_at DESC LIMIT 20;
   EOF
   $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/look.sql -c 8 -j 4 -T 30 -R 2000 -l --log-prefix=/tmp/lg >/dev/null
   lat
   ```
   (Quick path: use `100000` as above, matching `N_USERS=100k`; full path: `2000000`.)
4. Write-side cost: time an insert burst with and without the extra indexes:
   ```sh
   putf ins.sql <<'EOF'
   \set uid random(1, 100000)
   INSERT INTO orders (id, user_id, status, total_cents, currency, created_at)
   VALUES (nextval('o_seq'), :uid, 'pending', 1999, 'USD', now());
   EOF
   pg -c "CREATE SEQUENCE IF NOT EXISTS o_seq START 900000001"
   $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/ins.sql -c 8 -j 4 -T 20 | grep tps
   ```
   Run with only the PK, then with each index added.
5. BRIN. Check `SELECT attname, correlation FROM pg_stats WHERE tablename = 'orders' AND attname IN ('id', 'created_at')`.
   Build a BRIN index on `orders(created_at)` and on a copy physically sorted by `created_at`, then compare size
   and a one-month range query:
   ```sql
   CREATE INDEX o_brin ON orders USING brin (created_at) WITH (pages_per_range = 32);
   CREATE TABLE orders_sorted AS SELECT * FROM orders ORDER BY created_at;
   CREATE INDEX os_brin ON orders_sorted USING brin (created_at) WITH (pages_per_range = 32);
   ANALYZE orders_sorted;
   SELECT pg_size_pretty(pg_relation_size('o_brin')) AS brin_unsorted, pg_size_pretty(pg_relation_size('os_brin')) AS brin_sorted;
   EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM orders_sorted WHERE created_at >= '2025-12-01' AND created_at < '2026-01-01';
   ```
   (Adjust the dates to the range present in your data: `SELECT min(created_at), max(created_at) FROM orders`.)

**What to measure.** `index_bytes` for each variant; `insert_s` and `wal_bytes` for random versus ordered keys;
plan type, `Buffers`, `Heap Fetches` and `Execution Time` per index in task 2; lookup p50/p99 (task 3); insert
`tps` as indexes accumulate (task 4); BRIN size in KB and `correlation`.

**Expected observations.**

* Random-key index is about 1.2-1.5x larger than the ordered one (a development run at 2 M rows: 76 MB versus
  60 MB, ratio 1.27). Insert time of the random key is 1.5-4x slower and grows when the index outgrows
  `shared_buffers` (development run: 7.7 s versus 3.2 s); WAL volume is similar-to-higher (1.0-2x) at quick-path
  scale and much higher at full scale. Tree depth is 3 levels (`bt_metap` reports level 2) for both.
* Task 2: no index means a seq scan and `Rows Removed by Filter` in the millions; `(user_id)` helps but must sort
  (Sort node or heap visits for all of that user's rows); `(status, user_id)` cannot serve the `ORDER BY` and is
  worse than `(user_id, ...)`; `(user_id, status, created_at DESC)` removes the sort and reads about 20 index
  entries plus up to 20 heap pages; the partial index is 5-6x smaller than the full composite (status has six values,
  `paid` is a minority) and as fast; the covering index gives `Index Only Scan` with `Heap Fetches: 0` only after
  `VACUUM`.
* Each additional index lowers insert `tps`: expect roughly 10-25 % per added secondary index on this narrow
  table **(hardware-dependent)**, and it never recovers.
* BRIN on a column that is *not* correlated with heap order is tiny but useless (the plan reads most of the table);
  on the sorted copy it is a few hundred KB and a month range reads about 1/72 of the table. Whether
  `orders.created_at` is correlated is a property of the generator: **measure `pg_stats.correlation` and report it
  rather than assuming**.

**Break it.** Make the planner ignore a perfect index. On the `o_usc` index run the same query with the three
classic mistakes and record which plan each produces: (a) `WHERE user_id::text = '7'`, (b) `WHERE user_id = 7 OR
status = 'paid'`, (c) `WHERE lower(status) = 'paid'`. Then fix each (expression index, `UNION ALL`, remove the
function) and prove the fix with the plan. Finally, drop `o_usc`, keep only `o_u`, and run the lookup load again:
p99 for heavy users should visibly degrade, because a heavy buyer has tens of thousands of rows to sort.

**Reflection.**

1. Why is a UUIDv4 primary key measurably more expensive than a time-ordered key, and what exactly does it cost
   in WAL (README 4.1 full-page images, 5.2)?
2. Write the one-sentence rule for column order in a composite index and test it against your results.
3. For which of your five candidate indexes is the write cost not worth it at 1,000 inserts/s? Show the arithmetic.
4. What did `Heap Fetches` tell you about vacuum, and why is that an *index* problem only on the surface?

**Cleanup.** `pg -c "DROP TABLE k_seq, k_rand, orders_sorted" -c "DROP INDEX IF EXISTS o_u, o_su, o_usc, o_paid, o_usc_i, o_brin" -c "DELETE FROM orders WHERE id > 900000000" -c "DROP SEQUENCE o_seq"`.

---

## Lab 6: MVCC, HOT updates, bloat and the held-back horizon

**Goal.** Watch row versions appear in the heap, measure HOT updates versus index-touching updates, and show
that a single idle transaction defeats cleanup.

**Prerequisites.** `pageinspect` installed (Lab 1). Autovacuum is disabled per table so that you control vacuum.

```sh
mk() {  # usage: mk ["<extra storage options>"] ["<extra DDL>"]   (re)creates acct with autovacuum off
pg -q <<SQL
DROP TABLE IF EXISTS acct;
CREATE TABLE acct (id int PRIMARY KEY, bal int NOT NULL, pad text NOT NULL DEFAULT repeat('x', 100))
  WITH (autovacuum_enabled = off${1:+, $1});
INSERT INTO acct SELECT i, 0 FROM generate_series(1, 500000) i;
${2}
ANALYZE acct;
SELECT pg_stat_reset();
SQL
}
putf upd.sql <<'EOF'
\set id random(1, 500000)
UPDATE acct SET bal = bal + 1 WHERE id = :id;
EOF
upd() {  # usage: upd [seconds]  -- runs the update storm and prints the WAL it generated
  local L0; L0=$(pg -qAtc "SELECT pg_current_wal_lsn()")
  $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/upd.sql -c 8 -j 4 -T "${1:-20}" | grep -E "processed|tps"
  pg -qAtc "SELECT 'wal_generated=' || pg_size_pretty(pg_wal_lsn_diff(pg_current_wal_lsn(), '$L0'))"; }
stats() {
  pg -c "SELECT pg_size_pretty(pg_relation_size('acct')) AS heap, n_tup_upd, n_tup_hot_upd,
                round(100.0 * n_tup_hot_upd / nullif(n_tup_upd, 0), 1) AS hot_pct, n_dead_tup
         FROM pg_stat_user_tables WHERE relname = 'acct'"; }
mk
```

**Tasks.**

1. Versions by hand. Update one row twice and look at the tuple headers:
   ```sql
   SELECT ctid, xmin, xmax, id, bal FROM acct WHERE id = 1;
   UPDATE acct SET bal = bal + 1 WHERE id = 1;
   SELECT ctid, xmin, xmax, id, bal FROM acct WHERE id = 1;
   SELECT lp, t_xmin, t_xmax, t_ctid, (t_infomask2 & 16384) <> 0 AS hot_updated, (t_infomask2 & 32768) <> 0 AS heap_only
   FROM heap_page_items(get_raw_page('acct', 0)) WHERE lp <= 3;
   ```
   (`hot_updated` and `heap_only` are the `HEAP_HOT_UPDATED` and `HEAP_ONLY_TUPLE` bits.) Page 0 was loaded full
   (fillfactor 100), so the new version of row 1 went to another page: the old version's `t_xmax` is now the
   updater's xid and its `t_ctid` points at the new location. Explain both, and why this update was not HOT.
2. HOT baseline (no extra index), no long transaction: `mk`, then `upd 20`, then `stats`. Record `hot_pct`, heap size
   and the WAL generated (take `pg_current_wal_lsn()` before and after).
3. Kill HOT with an index on the updated column: `mk "" "CREATE INDEX acct_bal ON acct (bal);"`, run `upd 20`,
   `stats`, and compare WAL per update (`wal_generated` divided by `n_tup_upd`).
4. Free space for HOT: `mk "fillfactor = 80"`, run `upd 20`, `stats`.
5. The held-back horizon. Recreate the plain table (`mk`). In terminal A open a transaction that takes a
   snapshot and then does nothing:
   ```sql
   BEGIN ISOLATION LEVEL REPEATABLE READ;
   SELECT count(*) FROM acct;      -- now sit here, "idle in transaction"
   ```
   In terminal B run `upd 20` and `stats`; look at `pg_stat_activity` (`state`, `xact_start`, `backend_xmin`)
   and run `pg -c "VACUUM (VERBOSE) acct"` while A is still open (read the `dead row versions cannot be removed
   yet` line). Then `COMMIT` in A, run `VACUUM (VERBOSE) acct` again, and check `pg_relation_size`.

**What to measure.** `hot_pct`; `heap` size growth versus `n_tup_upd x row_size`; `wal_bytes_per_update`;
`n_dead_tup`; `removable` versus `cannot be removed yet` counts in `VACUUM VERBOSE`.

**Expected observations (from a development run at 500 k rows, 8 clients, 20 s, about 450 k updates).**

* Task 2: `hot_pct` about 95-100 %; heap about 70 MB with almost no growth, because opportunistic page pruning
  reclaims dead versions; WAL about 150-250 bytes per update.
* Task 3: `hot_pct` 0 %; every update writes a new index entry; WAL per update is 2-3x higher (about 450-550 bytes
  measured); heap still barely grows *if no old snapshot exists* (pruning still removes dead heap tuples, leaving
  4-byte stubs the index still points at, until `VACUUM`).
* Task 4: lower `tps` (the table is 20-25 % bigger to start with) but `hot_pct` near 100 %.
* Task 5: with a snapshot held, nothing can be pruned: the heap grows by approximately
  `updates x 130-140 bytes` (measured: 70 MB to 126 MB for about 437 k updates), `hot_pct` collapses to almost 0
  (pages fill up, so there is no room for same-page versions), and `VACUUM VERBOSE` reports hundreds of
  thousands of dead row versions that "cannot be removed yet". After `COMMIT`, `VACUUM` removes them, but **the
  file does not shrink**: the space is merely reusable.

**Break it.** Make the problem silent in production style: keep terminal A idle for the whole run with no
`pg_stat_activity` check, then discover it only from symptoms (`n_dead_tup` climbing, `last_autovacuum` empty,
heap growing). Now arm the safety net: `pg -c "ALTER DATABASE app SET idle_in_transaction_session_timeout = '30s'"`,
reconnect, repeat task 5 and observe that the offending session is terminated (`FATAL: terminating connection due
to idle-in-transaction timeout`) and cleanup resumes. Reset with `ALTER DATABASE app RESET idle_in_transaction_session_timeout`.

**Reflection.**

1. Why did heap size barely grow in task 3 even without HOT, and what *does* grow? (Index size, WAL.)
2. State the exact conditions for a HOT update and the two practical levers (fillfactor, not indexing hot columns).
3. List four things besides an idle transaction that hold the xmin horizon back (README 8.2) and the query that finds each.
4. Autovacuum would trigger at `50 + 0.2 x reltuples` dead rows. What is that number for `acct`, and why is it a poor
   threshold for a 500 M-row table?

**Cleanup.** `pg -c "DROP TABLE acct"`.

---

## Lab 7: Every anomaly, every isolation level (two sessions)

**Goal.** Reproduce each anomaly by hand at READ COMMITTED, REPEATABLE READ and SERIALIZABLE, fill in the matrix of
what PostgreSQL actually does, and fix write skew three ways.

**Prerequisites.** Two terminals, each running `pgi` (call them S1 and S2). Setup (either terminal):

```sql
CREATE TABLE acct2 (id int PRIMARY KEY, bal int NOT NULL);
INSERT INTO acct2 VALUES (1, 100), (2, 100);
CREATE TABLE doctors (name text PRIMARY KEY, on_call boolean NOT NULL);
INSERT INTO doctors VALUES ('alice', true), ('bob', true);
```

For each scenario run the schedule at each level, replacing `LEVEL` with `READ COMMITTED`, `REPEATABLE READ`,
`SERIALIZABLE`. Reset the data between runs (`UPDATE acct2 SET bal = 100; DELETE FROM acct2 WHERE id > 2; UPDATE doctors SET on_call = true;`).

| Scenario | S1 | S2 | What to record |
|---|---|---|---|
| A. Dirty read | `BEGIN LEVEL; UPDATE acct2 SET bal = 0 WHERE id = 1;` | `BEGIN LEVEL; SELECT bal FROM acct2 WHERE id = 1;` then S1 `ROLLBACK` | value S2 sees |
| B. Non-repeatable read | `BEGIN LEVEL; SELECT bal FROM acct2 WHERE id = 1;` | `UPDATE acct2 SET bal = 150 WHERE id = 1;` (autocommit) | S1 runs the `SELECT` again: same value? |
| C. Phantom | `BEGIN LEVEL; SELECT count(*) FROM acct2 WHERE bal >= 100;` | `INSERT INTO acct2 VALUES (3, 100);` | S1 re-runs the count |
| D. Lost update (app-side read-modify-write) | `BEGIN LEVEL; SELECT bal FROM acct2 WHERE id = 1;` (100) | `BEGIN LEVEL; SELECT bal FROM acct2 WHERE id = 1;` (100) | S1 `UPDATE acct2 SET bal = 110 WHERE id = 1; COMMIT;` then S2 `UPDATE acct2 SET bal = 120 WHERE id = 1; COMMIT;`: S2 result, final `bal` |
| D2. Atomic update | as D but both use `SET bal = bal + 10`, and S2 issues its `UPDATE` *before* S1 commits | | does S2 wait? final `bal` |
| E. Read skew | `BEGIN LEVEL; SELECT bal FROM acct2 WHERE id = 1;` | `BEGIN; UPDATE acct2 SET bal = bal - 30 WHERE id = 1; UPDATE acct2 SET bal = bal + 30 WHERE id = 2; COMMIT;` | S1 then reads `id = 2`: sum of the two reads (should be 200) |
| F. Write skew | `BEGIN LEVEL; SELECT count(*) FROM doctors WHERE on_call;` (2) | `BEGIN LEVEL; SELECT count(*) FROM doctors WHERE on_call;` (2) | S1 `UPDATE doctors SET on_call = false WHERE name = 'alice'; COMMIT;`, S2 `... 'bob'; COMMIT;`: does it succeed, final count |

Fill in this matrix (write "possible" or "prevented", and for aborts the SQLSTATE; verify against
the README 10.2 table):

| Anomaly | READ COMMITTED | REPEATABLE READ | SERIALIZABLE |
|---|---|---|---|
| A dirty read | | | |
| B non-repeatable read | | | |
| C phantom | | | |
| D lost update | | | |
| E read skew | | | |
| F write skew | | | |

Also `SHOW default_transaction_isolation;`, and run scenario A with `READ UNCOMMITTED` to confirm it behaves as
READ COMMITTED.

**Tasks beyond the matrix.**

1. Fix F three ways and re-run with S1 and S2 at READ COMMITTED or REPEATABLE READ: (a) `SERIALIZABLE` with a
   retry; (b) `SELECT ... FROM doctors WHERE on_call FOR UPDATE` as the first statement in each transaction;
   (c) a constraint. For (c) the doctors case has no natural constraint, so do the room-booking variant, which
   does:
   ```sql
   CREATE EXTENSION IF NOT EXISTS btree_gist;
   CREATE TABLE booking (room int NOT NULL, during tstzrange NOT NULL,
                         EXCLUDE USING gist (room WITH =, during WITH &&));
   -- S1 and S2 both: BEGIN; SELECT count(*) FROM booking WHERE room = 1 AND during && tstzrange('2026-01-01 10:00+00','2026-01-01 11:00+00');
   -- both see 0 and both INSERT overlapping ranges: the second INSERT or COMMIT fails with 23P01 at every isolation level.
   ```
   Explain why (b) does **not** fix the booking case (no row to lock).
2. Measure retry cost under load with a write-skew workload at each level. The script keeps at least one of two
   "doctors" on call; the monitor counts observations of zero on call:
   ```sh
   pg -c "DROP TABLE IF EXISTS rota" -c "CREATE TABLE rota (doc int PRIMARY KEY, on_call boolean NOT NULL)" \
      -c "INSERT INTO rota VALUES (1, true), (2, true)"
   for LVL in "READ COMMITTED" "REPEATABLE READ" "SERIALIZABLE"; do
   $COMPOSE exec -T postgres sh -c "cat > /tmp/skew.sql" <<EOF
   \set d random(1, 2)
   BEGIN ISOLATION LEVEL $LVL;
   SELECT on_call::int AS mine FROM rota WHERE doc = :d \gset
   \if :mine = 0
   UPDATE rota SET on_call = true WHERE doc = :d;
   \else
   SELECT count(*) AS n FROM rota WHERE on_call \gset
   \if :n >= 2
   UPDATE rota SET on_call = false WHERE doc = :d;
   \endif
   \endif
   COMMIT;
   EOF
   pg -qc "UPDATE rota SET on_call = true"
   $COMPOSE exec -T postgres sh -c 'for i in $(seq 1 400); do psql -U app -d app -qAtc "SELECT count(*) FROM rota WHERE on_call"; done | sort -n | uniq -c' > /tmp/watch.txt &
   $COMPOSE exec -T postgres pgbench -U app -d app -n -f /tmp/skew.sql -c 8 -j 2 -T 5 --max-tries=50 | grep -E "failed|retried|tps"
   wait; echo "== $LVL: observed on-call counts (count of observations):"; cat /tmp/watch.txt
   done
   ```

**What to measure.** The anomaly matrix; SQLSTATEs; `failed transactions`, `transactions retried` and `tps` per level;
the number of observations with zero doctors on call.

**Expected observations.**

* Matrix for PostgreSQL 16: A prevented everywhere (READ UNCOMMITTED is READ COMMITTED). B and C possible at READ
  COMMITTED, prevented at REPEATABLE READ (snapshot isolation; no phantoms). D: at READ COMMITTED both succeed and the
  final value is 120 (S1's update is lost); at REPEATABLE READ S2's `UPDATE` fails with `40001` `could not serialize
  access due to concurrent update`; D2 is safe at READ COMMITTED (S2 waits, final 120). E possible at READ COMMITTED
  (S1 reads 100 and then 130: sum 230, not 200), prevented at REPEATABLE READ. F possible at READ COMMITTED **and REPEATABLE READ** (both
  commit, zero on call) and prevented at SERIALIZABLE (one `COMMIT` fails with `40001`).
* Task 2 (development run): at READ COMMITTED and REPEATABLE READ the monitor sees `0` on call tens of times in 400
  samples; at SERIALIZABLE never. READ COMMITTED has 0 retries; REPEATABLE READ retries roughly half of its
  transactions (first-updater-wins aborts); SERIALIZABLE retries a similar fraction, with a few thousand retries in
  5 s and `tps` in the same order of magnitude **(hardware-dependent)**. `--max-tries` turns aborts into latency
  instead of errors.

**Break it.** Drop `--max-tries=50` from the SERIALIZABLE run: the failed-transaction percentage jumps (tens of
percent at 8 clients on 2 rows). That is what an application without a retry loop sees. Then explain why adding an
index would reduce spurious SERIALIZABLE aborts on a *larger* rota table (README 10.5: sequential scans take
relation-level SIREAD locks).

**Reflection.**

1. Why is Postgres REPEATABLE READ stronger than the SQL-standard definition and yet still allows write skew?
2. Which of the three fixes would you choose for: a stock decrement, a meeting-room booking, a "max 3 admins per
   tenant" rule?
3. What must a retry loop re-do, and what must it never repeat (external side effects)?
4. How does MySQL/InnoDB's REPEATABLE READ differ for `UPDATE` (README 10.2)?

**Cleanup.** `pg -c "DROP TABLE acct2, doctors, rota" -c "DROP TABLE IF EXISTS booking"`.

---

## Lab 8: Locks: the lock queue, `SKIP LOCKED`, deadlocks

**Goal.** Reproduce the DDL lock-queue outage, build a correct work queue, and reproduce and fix a deadlock,
measuring each.

**Prerequisites.** Three terminals (A, B, C), each `pgi`. Tables:

```sh
pg <<'SQL'
CREATE TABLE lq (id int PRIMARY KEY, v int NOT NULL);
INSERT INTO lq SELECT i, 0 FROM generate_series(1, 1000) i;
CREATE TABLE jobs (id bigint PRIMARY KEY, status text NOT NULL DEFAULT 'queued',
                   attempts integer NOT NULL DEFAULT 0, started_at timestamptz);
INSERT INTO jobs (id) SELECT i FROM generate_series(1, 1000000) i;
CREATE TABLE accounts (id integer PRIMARY KEY, bal bigint NOT NULL);
INSERT INTO accounts SELECT i, 1000000 FROM generate_series(1, 20) i;
ANALYZE;
SQL
```

**Part A: the lock queue.**

1. Terminal C: start a steady reader on `lq` at 200 tx/s (open loop):
   ```sh
   putf rd.sql <<'EOF'
   SELECT v FROM lq WHERE id = 1;
   EOF
   $COMPOSE exec -T postgres pgbench -U app -d app -n -f /tmp/rd.sql -c 4 -j 2 -T 60 -R 200 -P 2
   ```
2. Terminal A at t = 10 s: `BEGIN; SELECT count(*) FROM lq;` and leave it open (this holds `ACCESS SHARE`).
3. Terminal B at t = 15 s: `ALTER TABLE lq ADD COLUMN note text;` (blocks). Look from a fourth `pg` call:
   ```sql
   SELECT pid, pg_blocking_pids(pid) AS blocked_by, wait_event_type, state, now() - query_start AS waiting, left(query, 50)
   FROM pg_stat_activity WHERE datname = 'app' AND pid <> pg_backend_pid() ORDER BY query_start;
   SELECT pid, mode, granted, relation::regclass FROM pg_locks WHERE relation = 'lq'::regclass ORDER BY granted DESC;
   ```
4. Watch terminal C's per-interval output: after B starts waiting, readers stop completing. At t = 40 s `COMMIT` in A.
5. Repeat, but in B first run `SET lock_timeout = '2s'; ALTER TABLE lq ADD COLUMN note2 text;`.

**Part B: a queue.**

6. Naive claim (no skip): each worker claims the lowest queued id. Run 16 workers for 20 s, then count double claims
   (`attempts > 1`), then do the same with `SKIP LOCKED`:
   ```sh
   putf claim_naive.sql <<'EOF'
   UPDATE jobs SET status = 'running', attempts = attempts + 1, started_at = now()
    WHERE id = (SELECT id FROM jobs WHERE status = 'queued' ORDER BY id LIMIT 1) RETURNING id;
   EOF
   putf claim_skip.sql <<'EOF'
   UPDATE jobs SET status = 'running', attempts = attempts + 1, started_at = now()
    WHERE id = (SELECT id FROM jobs WHERE status = 'queued' ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING id;
   EOF
   run_claim() { $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/$1 -c 16 -j 4 -T 20 | grep -E "tps|latency average"
     pg -qAtc "SELECT 'double_claims=' || count(*) FROM jobs WHERE attempts > 1"; }
   pg -c "UPDATE jobs SET status='queued', attempts=0, started_at=NULL"; run_claim claim_naive.sql
   pg -c "UPDATE jobs SET status='queued', attempts=0, started_at=NULL"; run_claim claim_skip.sql
   pg -c "CREATE INDEX jobs_queued ON jobs (id) WHERE status = 'queued'"
   pg -c "UPDATE jobs SET status='queued', attempts=0, started_at=NULL"; run_claim claim_skip.sql
   ```

**Part C: deadlocks.**

7. By hand, in A and B with `\timing on`: A `BEGIN; UPDATE accounts SET bal = bal - 1 WHERE id = 1;`, B `BEGIN; UPDATE
   accounts SET bal = bal - 1 WHERE id = 2;`, A `UPDATE accounts SET bal = bal + 1 WHERE id = 2;` (waits), B `UPDATE
   accounts SET bal = bal + 1 WHERE id = 1;`. Time how long until one side gets `ERROR: deadlock detected`
   (SQLSTATE `40P01`) and read the server log: `docker logs --tail 20 sdm-postgres 2>&1 | grep -B2 -A8 deadlock`.
8. Under load, with 16 clients hammering the same 20 account rows, unordered then ordered:
   ```sh
   putf xfer_bad.sql <<'EOF'
   \set a random(1, 20)
   \set b random(1, 20)
   BEGIN;
   UPDATE accounts SET bal = bal - 10 WHERE id = :a;
   UPDATE accounts SET bal = bal + 10 WHERE id = :b;
   COMMIT;
   EOF
   putf xfer_ok.sql <<'EOF'
   \set a random(1, 20)
   \set b random(1, 20)
   \set lo least(:a, :b)
   \set hi greatest(:a, :b)
   BEGIN;
   SELECT 1 FROM accounts WHERE id IN (:lo, :hi) ORDER BY id FOR UPDATE;
   UPDATE accounts SET bal = bal - 10 WHERE id = :a;
   UPDATE accounts SET bal = bal + 10 WHERE id = :b;
   COMMIT;
   EOF
   for f in xfer_bad.sql xfer_ok.sql; do
     pg -qAtc "SELECT pg_stat_reset()" >/dev/null
     $COMPOSE exec -T postgres pgbench -U app -d app -n -M prepared -f /tmp/$f -c 16 -j 4 -T 15 | grep -E "failed|latency average|tps"
     pg -qAtc "SELECT 'deadlocks=' || deadlocks FROM pg_stat_database WHERE datname = 'app'"
   done
   ```

**What to measure.** Reader completions and latency per interval during the queue; `blocked_by` chains; `tps` and
`double_claims` for each queue variant; seconds until `40P01`; `deadlocks` and `failed transactions` per script.

**Expected observations.**

* Part A: before step 2, readers run at about 200 tx/s with p99 of a few ms. Once B waits, **every reader stalls**
  even though A holds only `ACCESS SHARE` (readers queue behind B's pending `ACCESS EXCLUSIVE`); the `-P 2` interval lines show `tps` falling to 0 and `lag` growing; `pg_blocking_pids` shows B blocked by A and readers blocked by B. After `COMMIT` in A everything drains.
  With `lock_timeout = '2s'` B fails with `canceling statement due to lock timeout` and the readers recover within
  about 2 s.
* Part B: the naive claim shows `double_claims` in the hundreds to thousands (two workers read the same id, both
  update it; in READ COMMITTED the second does not re-check `status`) and low `tps`; `SKIP LOCKED` has
  `double_claims=0` and several times the `tps`; adding the partial index keeps the claim fast as the queue head
  moves (without it the scan crawls over a growing prefix of `running` rows). A development run on 2 M rows:
  naive about 3,200 tps with 5,600 double claims; `SKIP LOCKED` plus partial index about 17,000 tps and 0.
* Part C: the manual deadlock takes about `deadlock_timeout` = 1 s to resolve (`40P01` on one side). Under load the
  unordered script produces dozens of deadlocks and a large latency penalty (each costs at least 1 s of stall for
  the participants: a development run had `latency average` near 590 ms and `tps` near 26); the ordered script has
  `deadlocks=0`.

**Break it.** `SET deadlock_timeout = '10s'` for the session of one client (or `ALTER SYSTEM SET deadlock_timeout
= '10s'` plus reload) and rerun `xfer_bad.sql`: throughput collapses by an order of magnitude because every cycle
now stalls 10 s before detection. Restore with `ALTER SYSTEM RESET deadlock_timeout`.

**Reflection.**

1. Draw the lock queue of Part A with three transactions and explain which one you would kill and why.
2. Which three settings or habits would have prevented the outage (README 11)?
3. Why is a `LIMIT 1` subquery without `FOR UPDATE` unsafe in READ COMMITTED, even though the outer `UPDATE`
   locks the row?
4. A foreign key adds a `FOR KEY SHARE` lock on the parent. Describe a deadlock it could cause.

**Cleanup.** `pg -c "DROP TABLE lq, jobs, accounts"`.

---

## Lab 9: `EXPLAIN ANALYZE` tuning on real volumes

**Goal.** Reproduce the planner's cost arithmetic from `pg_class`, find the first node where estimates diverge,
fix a correlated-column misestimate with extended statistics, force and compare join algorithms, and watch a
plan flip after stale statistics.

**Prerequisites.** Lab 1 tables with `orders_pkey` and `users`. Full path (20 M orders) recommended; the effects
exist on the quick path but are smaller. `SET max_parallel_workers_per_gather = 0;` in each psql session unless stated.

**Tasks.**

1. Reproduce a sequential-scan cost:
   ```sql
   SET max_parallel_workers_per_gather = 0;
   ANALYZE orders;
   SELECT relpages, reltuples::bigint,
          relpages * 1.0 + reltuples * 0.01 + reltuples * 0.0025 AS predicted_cost
   FROM pg_class WHERE relname = 'orders';
   EXPLAIN SELECT * FROM orders WHERE status = 'paid';
   ```
   They should match exactly (one filter operator). Add a second `AND total_cents > 5000` and predict
   `relpages + 0.01 x reltuples + 2 x 0.0025 x reltuples`. (Development check at 200 k rows: predicted 4,461 = plan cost.)
2. The three-level story of one query. Without any index on `user_id`, capture
   `EXPLAIN (ANALYZE, BUFFERS) SELECT * FROM orders WHERE user_id = 42 AND status = 'paid' ORDER BY created_at DESC LIMIT 20`.
   Apply the checklist of README 12.4: list `rows` estimate versus `actual`, `Rows Removed by Filter`, `Buffers`,
   cold versus warm. Create `(user_id, status, created_at DESC)` and capture the second plan. Record both
   `Execution Time` values and the page counts.
3. Correlated columns. Build a table with three columns that are functionally dependent (country determines
   region and locale), then show the estimate error and fix it:
   ```sql
   CREATE TABLE geo AS
   SELECT id, country,
          CASE WHEN country IN ('US','CA','MX','BR','AR') THEN 'AMER'
               WHEN country IN ('JP','KR','CN','IN','AU') THEN 'APAC' ELSE 'EMEA' END AS region,
          lower(country) || '_' || upper(country) AS locale, plan
   FROM users;
   ANALYZE geo;
   -- pick the most common (country, region, locale) combination
   SELECT country AS c, region AS r, locale AS l FROM geo GROUP BY 1, 2, 3 ORDER BY count(*) DESC LIMIT 1 \gset
   EXPLAIN (ANALYZE, TIMING OFF) SELECT * FROM geo WHERE country = :'c' AND region = :'r' AND locale = :'l';
   CREATE STATISTICS geo_dep (dependencies, ndistinct, mcv) ON country, region, locale FROM geo;
   ANALYZE geo;
   EXPLAIN (ANALYZE, TIMING OFF) SELECT * FROM geo WHERE country = :'c' AND region = :'r' AND locale = :'l';
   ```
   (Run the block in one psql session, for example with `pgi` or a single `pg <<'SQL'` heredoc, so that the `\gset`
   variables survive.) Compute the independence-assumption estimate (`rows x s_country x s_region x s_locale`) by hand from `pg_stats` and compare
   with the plan's `rows=`.
4. Join algorithms. Pick a recent date literal with `SELECT max(created_at) - interval '7 days' AS d0 FROM orders \gset`,
   then for `SELECT count(*) FROM orders o JOIN users u ON u.id = o.user_id WHERE u.country = :'c' AND o.created_at >= :'d0'`
   (in the same session as task 3) capture the default plan, then force alternatives one at a time with
   `SET enable_hashjoin = off`, `SET enable_mergejoin = off`, `SET enable_nestloop = off` (reset each time) and
   record `Execution Time` and node types. Then make a hash join spill: `SET work_mem = '64kB'` and look for
   `Batches: N > 1` and `Disk:` lines; `SET work_mem = '256MB'` and compare.
5. Where the time goes. Run `EXPLAIN (ANALYZE, BUFFERS)` for a cold and a repeated execution of the same query
   and report `shared read` versus `shared hit` and `Planning Time` versus `Execution Time`.

**What to measure.** `predicted_cost` versus plan cost; estimate-to-actual ratio at each node; `Execution Time`
and `Buffers` before and after each fix; spilled batches and `Sort Method` lines.

**Expected observations.**

* Task 1: exact match to the cost printed by `EXPLAIN` (with parallelism off). With parallelism on the cost differs
  because CPU cost is divided among workers.
* Task 2: the unindexed plan is a `Seq Scan` with `Rows Removed by Filter` of about 99.99 % of the table and about
  `relpages` buffers (full path: about 220 k pages, seconds of execution); the indexed plan is `Index Scan` with
  tens of buffers and a sub-millisecond to few-millisecond time. The ratio is typically 100-10,000x
  **(hardware-dependent)**. The row estimate versus actual miss for this query is a few x (tolerable).
* Task 3: before `CREATE STATISTICS`, the estimate is the product of three selectivities and is lower than the
  actual count by a factor of about `1 / (s_region x s_locale)` (10-100x for a top country). After `ANALYZE`, estimate
  and actual agree within about 10-20 %.
* Task 4: forcing a different algorithm changes time by 2-100x in at least one direction; the planner's default
  should be within about 2x of the best on correct statistics. Small `work_mem` shows `Hash Batches: 8` (or more)
  and `Disk` usage.

**Break it.** Stale statistics. Disable autovacuum for the table, load a differently distributed batch, and run the
same query without `ANALYZE`:
```sql
ALTER TABLE orders SET (autovacuum_enabled = off);
INSERT INTO orders (id, user_id, status, total_cents, currency, created_at)
SELECT 1000000000 + i, 42, 'paid', 100, 'USD', now() FROM generate_series(1, 2000000) i;   -- 2 M rows, one user
EXPLAIN (ANALYZE) SELECT * FROM orders WHERE user_id = 42 AND status = 'paid' ORDER BY created_at DESC LIMIT 20;
SELECT n_mod_since_analyze FROM pg_stat_user_tables WHERE relname = 'orders';
ANALYZE orders;
EXPLAIN (ANALYZE) SELECT * FROM orders WHERE user_id = 42 AND status = 'paid' ORDER BY created_at DESC LIMIT 20;
```
The estimate at the scan node for `user_id = 42` is off by orders of magnitude until `ANALYZE` runs; note whether the
plan also changes (it may stay an index scan, change to a bitmap or an index-only scan, or reorder joins in bigger
queries): the finding is the estimate-versus-actual gap, which is what silently flips plans in production. Clean up with
`DELETE FROM orders WHERE id >= 1000000000` and `ALTER TABLE orders RESET (autovacuum_enabled)`.

**Reflection.**

1. Why do three independent-looking predicates produce an estimate that is far too small, and what other situations
   break the independence assumption?
2. Which single number in a plan do you look at first and why (README 12.4, item 1)?
3. You see `Heap Fetches: 900000` on an index-only scan. What do you change: the query, the index or vacuum?
4. If an estimate is wrong and you cannot change statistics (for example a generic prepared plan), name two other levers.

**Cleanup.** `pg -c "DROP TABLE geo"` and drop any indexes you do not want to keep; reset session settings by reconnecting.

---

## Lab 10: Pagination and connection pooling

**Goal.** Show that `OFFSET` pagination is linear in the offset and keyset pagination is flat, then measure the
throughput-versus-connections curve with and without PgBouncer.

**Part A: OFFSET versus keyset (on the Lab 1 stack).**

1. Create the supporting index and a second page-fetch method:
   ```sql
   CREATE INDEX orders_created_id ON orders (created_at DESC, id DESC);
   ANALYZE orders;
   ```
2. By hand, time pages at offsets 0, 1,000, 100,000 and 1,000,000 (with `\timing on` or `EXPLAIN (ANALYZE, BUFFERS)`):
   ```sql
   SELECT id, created_at, total_cents FROM orders ORDER BY created_at DESC, id DESC OFFSET 100000 LIMIT 20;
   ```
   Then fetch the same page by keyset: take the last row of the previous page as the cursor.
   ```sql
   SELECT id, created_at, total_cents FROM orders
   WHERE (created_at, id) < ('2025-06-01 00:00:00+00', 500000)    -- the cursor from the previous page
   ORDER BY created_at DESC, id DESC LIMIT 20;
   ```
3. Load-test both with pgbench (random depth; the keyset script picks a random row as its cursor):
   ```sh
   putf pg_off.sql <<'EOF'
   \set o random(0, 500000)
   SELECT id, created_at, total_cents FROM orders ORDER BY created_at DESC, id DESC OFFSET :o LIMIT 20;
   EOF
   putf pg_key.sql <<'EOF'
   \set rid random(1, 1000000)
   SELECT quote_literal(created_at::text) AS c_ts, id AS c_id FROM orders WHERE id = :rid \gset
   SELECT id, created_at, total_cents FROM orders WHERE (created_at, id) < (:c_ts::timestamptz, :c_id)
   ORDER BY created_at DESC, id DESC LIMIT 20;
   EOF
   for f in pg_off.sql pg_key.sql; do
     $COMPOSE exec -T postgres pgbench -U app -d app -n -M simple -f /tmp/$f -c 4 -j 2 -T 20 -R 100 -l --log-prefix=/tmp/lg >/dev/null; echo "== $f"; lat; done
   ```
4. Duplicates under writes: page 1 by `OFFSET 0 LIMIT 20`, insert 5 newer rows, fetch page 2 by `OFFSET 20 LIMIT 20` and see the
   repeated rows; do the same with keyset and see none.

**Part B: pgbench with and without PgBouncer.**

5. Switch stacks (keep your data volume with `stop`):
   ```sh
   $COMPOSE stop
   export COMPOSE="docker compose -f infra/compose/postgres-replica.yml"
   $COMPOSE up -d primary pgbouncer
   until $COMPOSE exec -T primary pg_isready -U app -d app; do sleep 1; done
   $COMPOSE exec -T primary pgbench -U app -i -s 20 app             # 2 M accounts
   ```
   `max_connections` is 200 on this primary; PgBouncer runs in transaction mode with `default_pool_size` 20
   (container name `sdm-pgbouncer`, port 6432, same credentials).
6. Throughput versus client count, read-only, direct and pooled (select-only keeps the database CPU bound; add `-N` runs for write-heavy later):
   ```sh
   curve() {  # usage: curve <host> <port> <clients>
     $COMPOSE exec -T -e PGPASSWORD=app primary pgbench -h "$1" -p "$2" -U app -d app -S -M simple -c "$3" -j 4 -T 20 2>&1 \
       | grep -E "tps =|latency average|sorry|error|FATAL" | head -3; }
   for c in 10 50 200 1000; do echo "== direct c=$c";  curve localhost 5432 $c; done
   for c in 10 50 200 1000; do echo "== pooled c=$c";  curve pgbouncer 6432 $c; done
   ```
   While one run is in progress, in another terminal: `$COMPOSE exec -T primary psql -U app -d app -tAc "SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'"`
   (server-side connections) and the PgBouncer view
   `$COMPOSE exec -T -e PGPASSWORD=app primary psql -h pgbouncer -p 6432 -U app -d pgbouncer -c "SHOW POOLS"`.
7. Repeat the sweep with a write script (`-N`) and with a script that holds a transaction open for 50 ms
   (`SELECT pg_sleep(0.05)` inside `BEGIN; ... COMMIT;`) to see the effect of pinned server connections.

**What to measure.** `ms_per_page` versus depth for OFFSET and keyset (p50/p99 from `lat`); duplicated rows across
pages; `tps` and latency versus `c` for direct and pooled; server-side connection count; `cl_waiting` in `SHOW POOLS`.

**Expected observations.**

* OFFSET latency grows roughly linearly with the offset (about 200,000 rows examined for `OFFSET 200000 LIMIT 20`);
  by offset 1 M it is hundreds of ms to seconds on the full path; keyset latency is flat at sub-millisecond to
  a few ms at any depth. Under writes OFFSET repeats or skips rows; keyset does not.
* Direct: `tps` rises to a peak near 2-4x the number of CPU cores available to Docker (typically at `c` of 10-50 here), then
  flat or declining; at `c = 1000` the run fails with `FATAL: sorry, too many clients already` (limit 200); at
  `c = 200` it may brush the limit.
* Pooled: `tps` at `c = 1000` is within about 70-100 % of the peak (the pooler queues work outside the database;
  latency per transaction rises because of queueing, but throughput holds); server connections stay at about 20;
  `SHOW POOLS` reports `cl_waiting` in the hundreds at `c = 1000`. At low `c` pooling costs 0.1-0.3 ms per query
  (an extra hop), so pooled `tps` at `c = 10` is slightly lower than direct.
* The 50 ms open-transaction script pins server connections: pooled `tps` is capped near
  `default_pool_size / 0.05 s` = 400 tx/s no matter how many clients you add. That is Little's law at the pooler.

**Break it.** Set the pool too small and too large. With `DEFAULT_POOL_SIZE=2` (recreate the service:
`DEFAULT_POOL_SIZE=2 $COMPOSE up -d pgbouncer`) the pooled `tps` at `c = 200` collapses; with
`DEFAULT_POOL_SIZE=190` it resembles direct access. Then hold a session-level object through the pooler (`SET
search_path = foo` or `SELECT pg_advisory_lock(1)` in one session, then reconnect) and observe state leaking
between clients in transaction mode.

**Reflection.**

1. Which `c` is your peak, and how does it relate to core count? What does queueing theory say beyond it?
2. Why does a 16-core database want 30-100 server connections even for 10,000 clients (README 14)?
3. List five features that break in transaction pooling mode and a workaround for each.
4. Write the keyset query for `ORDER BY created_at DESC, id DESC` with an opaque cursor, and the index it needs.

**Cleanup.**
```sh
$COMPOSE down -v      # the replica stack; removes its volume. (Your Lab 1 volume is untouched.)
export COMPOSE="docker compose -f infra/compose/postgres.yml"
$COMPOSE up -d
```

---

## Lab 11: Partitioning and point-in-time recovery

**Goal.** Partition a time-series table, prove pruning, compare `DROP` of a partition with `DELETE`, then take a
physical backup with WAL archiving, destroy data, and restore to just before the mistake.

**Prerequisites.** `postgres.yml` stack (the stack does not enable archiving: you will). Disk: about 3x your
`events` data.

**Part A: partitioning.**

1. Load events into a staging table (timestamps start at an arbitrary instant, so read the range back):
   ```sh
   pg -c "CREATE TABLE events_stage (ts timestamptz, user_id bigint, session_id text, event_type text,
          page text, device text, country text, latency_ms double precision)"
   $SDM gen events --count $N_EVENTS --seed 105 --rate-per-sec 50 --header \
     | pg -c "\copy events_stage FROM STDIN WITH (FORMAT csv, HEADER true)"
   pg -c "SELECT min(ts), max(ts), count(*) FROM events_stage"
   ```
   (At `--rate-per-sec 50` one hour is 180,000 events: the quick path spans about 6 hours, the full path about 4.6 days
   or 111 hourly partitions.)
2. Create the partitioned table with hourly partitions generated from the data range, then load and analyze:
   ```sql
   CREATE TABLE events (LIKE events_stage) PARTITION BY RANGE (ts);
   SELECT min(ts) AS lo, max(ts) AS hi FROM events_stage \gset
   SELECT format('CREATE TABLE %I PARTITION OF events FOR VALUES FROM (%L) TO (%L)',
                 'events_' || to_char(h, 'YYYYMMDD_HH24'), h, h + interval '1 hour')
   FROM generate_series(date_trunc('hour', :'lo'::timestamptz), :'hi'::timestamptz, interval '1 hour') h \gexec
   CREATE INDEX events_user_ts ON events (user_id, ts);
   INSERT INTO events SELECT * FROM events_stage;
   ANALYZE events;
   SELECT tableoid::regclass AS part, count(*) FROM events GROUP BY 1 ORDER BY 1;
   ```
3. Pruning. `EXPLAIN (ANALYZE, COSTS OFF)` for (a) `WHERE ts >= :'hi'::timestamptz - interval '30 minutes'`, (b) a
   query with no `ts` predicate (`WHERE user_id = 5`), (c) a prepared statement with a parameter
   (`SET plan_cache_mode = force_generic_plan; PREPARE q(timestamptz) AS SELECT count(*) FROM events WHERE ts >= $1;
   EXPLAIN (ANALYZE, COSTS OFF) EXECUTE q('<a timestamp near the end of your range>')` in one session; look for
   `Subplans Removed`). Count the partitions scanned in each.
4. Retention. Time the deletion of the oldest hour two ways, with `\timing on`. On the unpartitioned staging table:
   `DELETE FROM events_stage WHERE ts < (SELECT date_trunc('hour', min(ts)) + interval '1 hour' FROM events_stage);`
   (also record WAL volume from `pg_current_wal_lsn()` before and after, and `n_dead_tup`). On the partitioned table:
   find the oldest partition with `SELECT inhrelid::regclass FROM pg_inherits WHERE inhparent = 'events'::regclass ORDER BY 1 LIMIT 1;`
   and `DROP TABLE` it.

**Part B: backup and PITR (follow the order exactly).**

5. Enable archiving and take a base backup:
   ```sh
   $COMPOSE exec -T postgres sh -c 'mkdir -p /var/lib/postgresql/archive && chown postgres:postgres /var/lib/postgresql/archive'
   pg -c "ALTER SYSTEM SET archive_mode = on" \
      -c "ALTER SYSTEM SET archive_command = 'test ! -f /var/lib/postgresql/archive/%f && cp %p /var/lib/postgresql/archive/%f'"
   $COMPOSE restart postgres; until $COMPOSE exec -T postgres pg_isready -U app -d app; do sleep 1; done
   $COMPOSE exec -T postgres pg_basebackup -h localhost -U app -D /var/lib/postgresql/base1 -Fp -X stream -c fast -P
   $COMPOSE exec -T postgres chown -R postgres:postgres /var/lib/postgresql/base1
   ```
6. Create the evidence, the mistake, and the recovery target. Record a checksum of the good data first:
   ```sh
   pg -c "\copy (SELECT * FROM users ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/users_good.csv; $SDM util checksum /tmp/users_good.csv
   pg -c "UPDATE users SET plan = 'pro' WHERE id <= 1000"            # legitimate change after the backup
   pg -c "\copy (SELECT * FROM users ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/users_expected.csv; $SDM util checksum /tmp/users_expected.csv
   T=$(pg -qAtc "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US') || '+00'"); echo "TARGET=$T"
   sleep 2
   pg -qAtc "DELETE FROM users WHERE country = 'US'"                  # the mistake
   pg -qAtc "SELECT pg_switch_wal()"                                  # SEPARATE call: the commit must be in an archived segment
   sleep 5
   ```
   The `pg_switch_wal()` must be its own statement: in the same multi-statement call it would run inside the
   transaction that contains the `DELETE`, and the commit record would land in an unarchived segment.
7. Restore into a separate container from the backup and the archive (the primary keeps running):
   ```sh
   rm -rf /tmp/m04-restore && mkdir -p /tmp/m04-restore
   docker cp sdm-postgres:/var/lib/postgresql/base1   /tmp/m04-restore/data
   docker cp sdm-postgres:/var/lib/postgresql/archive /tmp/m04-restore/archive
   docker run --rm -v /tmp/m04-restore/data:/d postgres:16 sh -c 'chown -R postgres:postgres /d && chmod 700 /d && touch /d/recovery.signal'
   time ( docker run -d --name sdm-restore -p 5440:5432 \
     -v /tmp/m04-restore/data:/var/lib/postgresql/data -v /tmp/m04-restore/archive:/archive:ro \
     postgres:16 postgres -c restore_command='cp /archive/%f %p' -c "recovery_target_time=$T" -c recovery_target_action=promote >/dev/null
     for i in $(seq 1 240); do   # up to 2 minutes; stop early if the container died
       [ "$(docker exec sdm-restore psql -U app -d app -qAtc 'SELECT NOT pg_is_in_recovery()' 2>/dev/null)" = t ] && break
       [ "$(docker inspect -f '{{.State.Running}}' sdm-restore)" = true ] || break
       sleep 0.5; done )
   docker logs sdm-restore 2>&1 | grep -E "starting point-in-time|redo starts|recovery stopping|redo done|archive recovery complete"
   docker exec sdm-restore psql -U app -d app -qAtc "COPY (SELECT * FROM users ORDER BY id) TO STDOUT WITH (FORMAT csv)" > /tmp/users_restored.csv
   $SDM util checksum /tmp/users_restored.csv      # must equal users_expected, not users_good and not the damaged table
   ```
   The wait loop polls `pg_is_in_recovery()`: a restored server accepts read-only connections *during* recovery, so
   `pg_isready` alone would let you read a half-recovered state.
8. Compute RTO: base-backup copy time plus restore time. Compute the RPO of this setup (data after the last
   archived segment is lost if the primary disk dies).

**What to measure.** Partitions scanned (prune versus no prune); `drop_ms` versus `delete_s`, WAL bytes of the
delete; `restore_s`; checksum equality; the log's `recovery stopping before commit of transaction N`.

**Expected observations.**

* Part A: (a) scans one or two partitions; (b) scans all of them (the planner cannot prune without the key; each
  partition's local index is probed, and planning time grows with partition count); (c) generic plans after five
  executions show `Subplans Removed: N` (run-time pruning). `DROP` of a partition takes milliseconds; the equivalent
  `DELETE` takes seconds to minutes, writes WAL proportional to the rows, and leaves dead tuples. The point is not
  that partitioning speeds queries (single-key lookups gain nothing) but that it makes retention and maintenance
  cheap.
* Part B: the log shows `starting point-in-time recovery to <T>`, then `recovery stopping before commit of
  transaction <N>, time <just after T>`, then `archive recovery complete`. The restored `users` checksum equals
  the *expected* checksum (including the legitimate `UPDATE`, excluding the `DELETE`). Restore time is dominated by
  the base backup size and WAL replay: seconds for this data, about 40 minutes for 500 GB at 250 MB/s plus 40 GB of WAL at
  100 MB/s (drill 15).

**Break it.** Do the same restore **without** the archive mounted (or after `rm` of the final archived segment) and
read the failure: `recovery ended before configured recovery target was reached` (the server cannot know the target
time is reached without seeing a later commit). Then repeat step 6 with `pg_switch_wal()` in the same call as the
`DELETE` and see that bug in action: this is the classic "the backup works until you need it" failure. Finally check whether
the backup could have told you about silent corruption: `pg -c "SHOW data_checksums"` is `off` by default in PostgreSQL 16, so
a flipped bit in a data page is **not** detected on read; state what you would enable (`initdb --data-checksums`) and what
`amcheck` (`bt_index_check`) adds for indexes.

**Reflection.**

1. A replica was running during the mistake. Why can it not help (README 15)?
2. What are the RPO and RTO of your backup, and which setting (or architecture) would bring RPO to zero?
3. Which single query would tell you the archive is silently failing (`pg_stat_archiver`)?
4. When would you choose hash partitioning on one server, and why is that not sharding?

**Cleanup.**
```sh
docker rm -f sdm-restore; rm -rf /tmp/m04-restore /tmp/users_*.csv
pg -c "ALTER SYSTEM RESET archive_mode" -c "ALTER SYSTEM RESET archive_command"
$COMPOSE restart postgres
$COMPOSE exec -T postgres rm -rf /var/lib/postgresql/base1 /var/lib/postgresql/archive
pg -c "DROP TABLE events, events_stage"
```
Full reset of the module: `docker compose -f infra/compose/postgres.yml down -v`.

---

## Tool requests

Capabilities that would have made these labs simpler; none are used above, and no flags have been invented.

| Wanted | Why |
|---|---|
| `sdm gen events --start TIMESTAMP` | Lab 11 and the project must read `min(ts)` back because the generator's start instant is not controllable; a fixed start makes partition DDL static. |
| `sdm gen orders --since/--until` (as `gen users` has) and a documented heavy-buyer ordering of `user_id` | Labs 5 and 9 and the project use fixed dates; a documented range avoids a "find the date range" step, and a documented rank order makes Zipfian `pgbench` parameters exact. |
| `sdm load sql --dsn ... --script FILE --rps R` (open-loop SQL generator) | Today `pgbench -R` plus a log post-processor (`lat`) is the open-loop path; a native tool would share the report format and the coordinated-omission guarantees of `sdm load http`. |
| `sdm util tail-lat` accepting `pgbench -l` logs | Lets the `awk` step in `lat` disappear and gives per-window percentiles. |
| `sdm util checksum --sql "SELECT ..." --dsn ...` | The export-to-CSV step in Labs 3 and 11 exists only to feed `sdm util checksum`. |
