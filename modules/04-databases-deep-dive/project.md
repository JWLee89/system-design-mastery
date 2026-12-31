# Module 04 project: the slow query clinic and a tiny key-value store with a write-ahead log

One multi-session project (about 16 to 24 hours over a week). It has two independent parts that exercise the two halves of the lesson:

* **Part A, the slow query clinic.** A 20-million-row PostgreSQL 16 database arrives with ten seeded defects: six slow queries and four hot or contended transactions. Each has a latency budget. You diagnose each one with evidence, fix it, prove the fix with before and after `EXPLAIN (ANALYZE, BUFFERS)` (or the equivalent state snapshot), pay attention to what each fix costs on the write side, and write a postmortem.
* **Part B, a tiny key-value store with a WAL.** You build a small durable store behind an HTTP API in any language: append-only log with per-record checksums, three fsync policies, crash recovery that tolerates a torn tail, a `kill -9` torture harness and an offline verifier. Compaction is a stretch goal.

Everything is specified by observable behavior: SQL, `psql`, `pgbench`, shell, HTTP and bytes in files. Write the KV store in whatever language you like; the harness is shell.

Prerequisites: lesson `README.md` sections 3 to 14 and 16, and Labs 1 to 10 (the clinic reuses Lab 1's tables and loading commands, Lab 7 and 8 for isolation and locks, Lab 9 for plans, Lab 10 for pooling; Part B builds on Lab 3 and the toy WAL of README 17.1).

---

## 1. Scenario

Northwind Market (the fictional company of the Module 03 project) ran a flash sale on Saturday. On Monday morning the on-call channel has ten tickets, all with the same shape: "it is slow" or "it is broken sometimes". You are the database engineer on call. The platform team gives you the production-sized staging database and the workload scripts that reproduce each ticket. Your job is to clear the board with evidence, not guesses, without making inserts meaningfully slower, and to leave behind a postmortem that stops the same defects from coming back.

The same week, the platform team asks a different question: "we keep saying we understand how a database makes writes durable; build the smallest one that really does." That is Part B: a store you can `kill -9` a thousand times and that never loses an acknowledged write.

## 2. Requirements

Numbering is stable; tests, evidence files and the design document refer to these IDs.

### 2.1 Part A requirements (the clinic)

| ID | Requirement | Priority | Checked by |
|---|---|---|---|
| CR1 | The database holds the specified dataset (section 4): row counts exactly as stated for your path, and `seed.sh` ran once without error. | Must | A0 checks |
| CR2 | Each of the ten cases meets its budget (section 6) when measured by `clinic/bench.sh` on your machine, with `SCALE` of at most 3. | Must | `accept.sh` |
| CR3 | Every fix is a re-runnable script in `clinic/fixes/` (SQL or shell, commented). Applying all of them, in order, to a freshly loaded and seeded database makes `accept.sh` pass (the replay test). | Must | A7 |
| CR4 | Each case has `clinic/evidence/Cxx/before.txt` and `after.txt`: the plan (`EXPLAIN (ANALYZE, BUFFERS)`) or, for non-query defects, the catalog or lock snapshot that proves the diagnosis and the fix. | Must | review |
| CR5 | Write-side cost is measured and bounded: insert throughput of `bench.sh ins` is at least 80 percent of the pre-fix baseline, and you add at most two net new indexes to `orders`. Each added index has its size in MB and the throughput it cost reported. | Must | `accept.sh`, review |
| CR6 | No data is lost or altered: `count(*)` and `sum(total_cents)` of `orders`, and `count(*)` of `users`, `order_items` and `sessions`, equal their post-seed values after all fixes (except `status` of the C08 hold batch, which you must not change). | Must | A6 check |
| CR7 | Constraints on the fix toolbox: no restart of Postgres, no change to `max_connections` or `shared_buffers`, no planner-switch settings (`enable_*`) as a fix, no `TRUNCATE`/reload to "fix" bloat. Per-table and per-role settings and `ALTER SYSTEM` followed by `pg_reload_conf()` are allowed and must appear in a fix script. | Must | review |
| CR8 | A postmortem (section 11) covering all ten cases including at least three things you tried that did not work. | Must | review |

### 2.2 Part B requirements (the store)

| ID | Requirement | Priority | Test |
|---|---|---|---|
| KR1 | HTTP API: `PUT /kv/{key}` (body is the value) returns 204; `GET /kv/{key}` returns 200 with the value or 404; `DELETE /kv/{key}` returns 204 whether or not the key existed. | Must | T01 |
| KR2 | Keys match `[A-Za-z0-9._-]{1,256}` (else 400). Values are 0 to 1,048,576 bytes (an empty value is a value; larger gets 413 and is not stored). | Must | T01 |
| KR3 | CLI: `kvd serve --dir D --port P [--fsync always\|interval:MS\|never]` (default `always`), `kvd verify --dir D`, `kvd dump --dir D`. Exit codes: 0 success, 2 usage, 3 corruption, 4 directory locked. | Must | T02, T05, T07 |
| KR4 | The log is `D/wal.log` with exactly the byte layout of section 12.2 (16-byte header, CRC-32 IEEE per record). | Must | T02 |
| KR5 | Sequence numbers start at 1, increase by exactly 1 per record and continue after a restart. | Must | T02, T04 |
| KR6 | Acknowledgement rule: a 2xx is sent only after the record has been handed to the operating system with `write(2)` (no user-space buffering that a `kill -9` would lose), and, for `always`, after `fsync`/`fdatasync` has returned. | Must | T03, T06 |
| KR7 | The three fsync policies behave as defined in section 12.3 and are observable through `GET /admin/stats`. | Must | T06 |
| KR8 | Recovery on startup replays the valid prefix, truncates a torn tail from the file, and prints `recovered records=N truncated_bytes=B last_seq=S` to stderr before listening. | Must | T04 |
| KR9 | A corrupt record that is followed by at least one valid record is corruption, not a torn tail: `serve` exits 3 without modifying the file and names the offset; `verify` exits 1 with `BAD offset=O reason=R`. | Must | T05 |
| KR10 | Crash safety: after any number of `kill -9` rounds at random moments, under all three policies, every acknowledged operation is reflected, and nothing the client never sent appears (the in-flight, unacknowledged operation may or may not have been applied). | Must | T03 |
| KR11 | One server per directory, enforced with an OS lock (`flock`/`fcntl`/`LockFileEx`) so that the lock disappears when the process is killed. | Must | T07 |
| KR12 | Concurrency: 16 concurrent clients writing disjoint keys; every acknowledged write survives `kill -9`; `last_seq` equals the number of acknowledged operations. | Must | T08 |
| KR13 | `verify` prints exactly `OK records=N last_seq=S torn_tail_bytes=B` (exit 0) or `BAD offset=O reason=R` with R in `crc,length,seq,magic` (exit 1). A torn tail is OK. | Must | T02, T04, T05 |
| KR14 | `dump` prints live keys as sorted `key<TAB>value` lines and works while the server is stopped. | Must | T02 |
| KR15 | `GET /admin/stats` returns JSON with integer fields `keys`, `last_seq`, `wal_bytes`, `synced_offset`, `recovery_ms` and string field `fsync`. | Must | T01, T06, T09 |
| KR16 | Snapshot and compaction (section 15, stretch goals S2). | Could | S2 tests |

### 2.3 Non-functional requirements (SLOs)

| ID | Attribute | Target | How measured |
|---|---|---|---|
| CN1 | Clinic read latency | Budgets of section 6, p99 at the stated rate, 30 s runs, open loop (`pgbench -R`, latency from the intended start) | `bench.sh`, `accept.sh` |
| CN2 | Clinic write cost | `ins` tps at least 80 percent of baseline | `accept.sh` |
| CN3 | Reproducibility | Every number in your postmortem names the path (sdm or SQL), `HOLD`, `SESSIONS`, `SCALE`, Postgres settings and machine | postmortem appendix |
| KN1 | `GET` latency | p99 under 5 ms at 5,000 rps over 100,000 keys, 64-byte values | T09 (`sdm load http`) |
| KN2 | `PUT`, `interval:50` | p99 under 5 ms at 2,000 rps | T09 |
| KN3 | `PUT`, `always` | p99 under 25 ms at 200 rps, one fsync per acknowledged write (SSD; see 12.3 for what to expect elsewhere) | T09 |
| KN4 | Recovery time | Under 10 s to replay about 1,000,000 records (about 100 MB) | T09, `recovery_ms` |
| KN5 | Crash survival | 30 rounds of T03 pass; 200 rounds pass before you call it done | T03 with `ROUNDS=200` |

"Reference machine" means 8 cores, an SSD, Docker with 6 GB RAM and the Compose Postgres of the labs (`shared_buffers=256MB`). On slower hardware set `SCALE` (for example `SCALE=2`) and every latency budget is multiplied by it; record the factor and justify it. A factor above 3 needs an explanation. The budgets were calibrated with a 200k-row smoke run of every case; the 20M-row absolute numbers are expectations you must confirm, not facts (section 18 lists what was and was not verified).

### 2.4 Non-goals and constraints

* One Postgres primary, no replicas, no partitioning of the clinic tables (Lab 11 covers those). Application code beyond the workload scripts is out of scope.
* The KV store is single node, single process, no replication, no authentication, no TLS. Keys and values are opaque bytes; the test harness uses printable ASCII only.
* Part B is not a Postgres exercise and Part A is not a coding exercise: do not mix them.
* Assumption that invalidates Part B if wrong: the filesystem honors `fsync` (local SSD or disk, not a network mount that lies). `kill -9` tests process crashes only; section 12.3 explains why that is weaker than power loss and how test T06 emulates the difference.

## 3. Estimation (you write this; here is the frame)

Fill section 3 of the design document with at least these rows; derive each with the arithmetic from lesson sections 3, 5 and 14 before you measure, and compare afterwards.

* Clinic: heap size of `orders` (20 M rows), `users`, `order_items`; size of `orders_pkey`, `orders_created_id` and of any index you add (index tuple header 8 B, line pointer 4 B, 90 percent leaf fill); height of each B-tree; the page count of `sessions` before and after bloat (30 percent of a page is not usable at fillfactor 70).
* Clinic: for C10, the number of server connections needed to serve 600 transactions per second of 30 ms each at 70 percent utilization (Little's law), versus 180 client connections.
* KV store: bytes per record (`25 + klen + vlen`), WAL size for 1,000,000 records of 16-byte keys and 64-byte values, and the replay time implied by a 200 MB/s sequential read plus CRC at 1 GB/s.
* KV store: the maximum `always` write rate of one client if one `fsync` costs 0.2 ms, 2 ms and 10 ms; what group commit would change.
* Sensitivity: which assumption, if 3x wrong, changes a decision (for example fsync latency).

---

# Part A: the slow query clinic

## 4. Setup, dataset and the seed script

All paths are relative to the repository root. Create a working directory `clinic/` there (it is yours; do not commit the results).

```sh
mkdir -p clinic/fixes clinic/evidence clinic/results
export SDM="$PWD/tools/target/release/sdm"                       # (cd tools && cargo build --release)
export EXEC="docker compose -f infra/compose/postgres.yml exec -T postgres"
export PSQL="$EXEC psql -U app -d app -v ON_ERROR_STOP=1 -q"
docker compose -f infra/compose/postgres.yml down -v             # start from an empty database
docker compose -f infra/compose/postgres.yml up -d
until $EXEC pg_isready -U app -d app; do sleep 1; done
$PSQL -c "CREATE EXTENSION IF NOT EXISTS pg_stat_statements"
```

### 4.1 Tables

These are the Lab 1 tables with the same names and columns (no keys yet; `seed.sh` adds them):

```sh
$PSQL <<'SQL'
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

### 4.2 Data, path 1: `sdm gen` (the same seeds as the labs)

| Path | users | products | orders | orders that have items |
|---|---|---|---|---|
| Full (the project) | 2,000,000 | 100,000 | 20,000,000 | first 2,000,000 (about 6 M `order_items` rows) |
| Smoke (200k, for rehearsing the scripts) | 20,000 | 10,000 | 200,000 | first 20,000 (about 60 k rows) |

```sh
NU=2000000; NO=20000000; NI=2000000; NP=100000          # smoke: NU=20000 NO=200000 NI=20000 NP=10000
$SDM gen users  --count $NU --seed 101 --header | $PSQL -c "\copy users FROM STDIN WITH (FORMAT csv, HEADER true)"
$SDM gen products --count $NP --seed 104 --header | $PSQL -c "\copy products FROM STDIN WITH (FORMAT csv, HEADER true)"
$SDM gen orders --count $NO --seed 102 --users $NU --user-skew zipf:1.1 --header \
  | $PSQL -c "\copy orders FROM STDIN WITH (FORMAT csv, HEADER true)"
$SDM gen order-items --orders $NI --products $NP --items-per-order mean:3 --seed 103 --header \
  | $PSQL -c "\copy order_items FROM STDIN WITH (FORMAT csv, HEADER true)"
```

The full load takes 5 to 15 minutes (hardware-dependent). If `sdm gen` prints `not implemented` in your checkout of the toolbox, use path 2.

### 4.3 Data, path 2: pure SQL fallback

Save this as `clinic/fallback.sql`. It produces the same tables with the same column names and similar shape (skewed buyers, six statuses, `created_at` increasing with `id`), but different values than `sdm`; every script in this project works on either. Expect 3 to 10 minutes for the full path.

```sql
-- Pure-SQL fallback loader. Variables: nu (users), no (orders), ni (orders that get items), np (products).
SELECT setseed(0.42) \gset
CREATE TABLE users (id bigint, username text, email text, country text, plan text,
                    created_at timestamptz, last_login_at timestamptz, is_active boolean);
CREATE TABLE products (id bigint, sku text, title text, category text, price_cents bigint,
                       currency text, stock integer, created_at timestamptz);
CREATE TABLE orders (id bigint, user_id bigint, status text, total_cents bigint, currency text,
                     created_at timestamptz);
CREATE TABLE order_items (order_id bigint, line_no integer, product_id bigint, quantity integer,
                          unit_price_cents bigint);
INSERT INTO users
SELECT i, 'user' || i, 'user' || i || '@example.com',
       (ARRAY['US','IN','BR','DE','GB','FR','JP','KR','CA','AU'])[1 + floor(random() * 10)::int],
       CASE WHEN r < 0.90 THEN 'free' WHEN r < 0.99 THEN 'pro' ELSE 'enterprise' END,
       ts, ts + random() * interval '300 days', random() < 0.9
FROM (SELECT i, random() AS r, timestamptz '2020-01-01' + random() * interval '5 years' AS ts
      FROM generate_series(1, :nu) i) s;
INSERT INTO products
SELECT i, 'SKU-' || lpad(i::text, 8, '0'), 'Product ' || i, 'cat' || (i % 50),
       (200 + exp(random() * 6) * 10)::bigint, 'USD', (random() * 1000)::int, timestamptz '2020-01-01'
FROM generate_series(1, :np) i;
INSERT INTO orders
SELECT i, 1 + floor(:nu * power(random(), 3))::bigint,       -- heavy buyers at low user ids
       CASE WHEN r < 0.05 THEN 'pending' WHEN r < 0.80 THEN 'delivered' WHEN r < 0.90 THEN 'shipped'
            WHEN r < 0.95 THEN 'paid' WHEN r < 0.98 THEN 'cancelled' ELSE 'refunded' END,
       (500 + random() * 20000)::bigint, 'USD',
       timestamptz '2020-01-01' + (i::float8 / :no) * interval '6 years'   -- id order == time order
FROM (SELECT i, random() AS r FROM generate_series(1, :no) i) s;
INSERT INTO order_items
SELECT o, ln, 1 + floor(random() * :np)::bigint, 1 + floor(random() * 4)::int, (200 + random() * 5000)::bigint
FROM generate_series(1, :ni) o, LATERAL generate_series(1, 1 + (o % 5)::int) ln;
```

```sh
$PSQL -v nu=$NU -v no=$NO -v ni=$NI -v np=$NP < clinic/fallback.sql
```

Check the counts before going on (done-when for milestone A0):

```sh
$PSQL -tA -c "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM products), (SELECT count(*) FROM orders), (SELECT count(*) FROM order_items)"
```

Optional safety net: stop the stack and copy the loaded volume so that you can rewind to "loaded, unseeded" in a minute instead of reloading (`docker compose ... stop`, then `docker run --rm -v sdm-postgres_pgdata:/v -v "$PWD/clinic":/b alpine tar czf /b/loaded.tgz -C /v .`; restore by the reverse). The volume name assumes Compose's default `<project>_pgdata` naming.

### 4.4 The seed script

`seed.sh` adds primary keys and the legitimate indexes, plants the defects, writes the workload scripts to `clinic/workload/` and prints defect fingerprints. Run it once, after the load. `HOLD` is the size of the batch of `on_hold` orders and `SESSIONS` the size of the `sessions` table; use the defaults on the full path and `HOLD=5000 SESSIONS=30000` on the smoke path.

Save as `clinic/seed.sh`:

```sh
#!/bin/sh
# clinic/seed.sh: create the ten seeded defects on top of the loaded Lab 1 tables, and write the workload
# scripts into clinic/workload/. Run ONCE on a freshly loaded database, from the repository root.
#   HOLD=500000 SESSIONS=300000 sh clinic/seed.sh        (full path)
#   HOLD=5000   SESSIONS=30000  sh clinic/seed.sh        (200k-row smoke path)
set -eu
EXEC=${EXEC:-docker compose -f infra/compose/postgres.yml exec -T postgres}
PSQL="$EXEC psql -U app -d app -v ON_ERROR_STOP=1 -q"
HOLD=${HOLD:-500000}
SESSIONS=${SESSIONS:-300000}
W=clinic/workload
mkdir -p "$W"

echo "== baseline keys and the 'legitimate' indexes"
$PSQL <<SQL
SET maintenance_work_mem = '512MB';
ALTER TABLE users       ADD PRIMARY KEY (id);
ALTER TABLE products    ADD PRIMARY KEY (id);
ALTER TABLE orders      ADD PRIMARY KEY (id);
ALTER TABLE order_items ADD PRIMARY KEY (order_id, line_no);
CREATE INDEX orders_created_id ON orders (created_at DESC, id DESC);   -- serves C03 and C05
CREATE INDEX orders_status     ON orders (status);                     -- serves C08
CREATE SEQUENCE clinic_orders_seq START 2000000000;                    -- ids for the insert benchmark
ANALYZE users; ANALYZE products; ANALYZE orders; ANALYZE order_items;
SQL

echo "== C02: composite index with the wrong column order"
$PSQL -c "CREATE INDEX orders_created_user ON orders (created_at, user_id)"

echo "== C06: a table to migrate (nothing to seed; the defect is in clinic/workload/migrate.sh)"

echo "== C07: bloat from update churn on an indexed column, autovacuum disabled"
$PSQL <<SQL
CREATE TABLE sessions (
  user_id      bigint PRIMARY KEY,
  token        text        NOT NULL,
  tier         text        NOT NULL,
  hits         integer     NOT NULL DEFAULT 0,
  last_seen_at timestamptz NOT NULL DEFAULT now(),
  payload      text        NOT NULL
);
INSERT INTO sessions
SELECT i, md5(i::text), (ARRAY['free','pro','enterprise'])[1 + (i % 3)::int], 0,
       now() - make_interval(secs => (i % 3600)), repeat('x', 40)
FROM generate_series(1, $SESSIONS) i;
CREATE INDEX sessions_last_seen ON sessions (last_seen_at);
ALTER TABLE sessions SET (autovacuum_enabled = false);   -- "temporarily, during the migration, 14 months ago"
ANALYZE sessions;
DO \$\$ BEGIN
  FOR k IN 1..12 LOOP UPDATE sessions SET hits = hits + 1, last_seen_at = clock_timestamp(); END LOOP;
END \$\$;
SQL

echo "== C09: write skew (teams must always keep one engineer on call)"
$PSQL <<SQL
CREATE TABLE teams  (team integer PRIMARY KEY);
CREATE TABLE oncall (team integer NOT NULL REFERENCES teams, member integer NOT NULL,
                     on_call boolean NOT NULL DEFAULT true, PRIMARY KEY (team, member));
INSERT INTO teams  SELECT g FROM generate_series(1, 200) g;
INSERT INTO oncall SELECT t, m FROM generate_series(1, 200) t, generate_series(1, 4) m;
SQL

echo "== C08: stale statistics (a hold batch that autovacuum will not analyze)"
$PSQL -c "UPDATE orders SET status = 'on_hold' WHERE id IN (SELECT id FROM orders ORDER BY created_at DESC, id DESC LIMIT $HOLD)"

echo "== workload scripts"
cat > $W/c01_email.sql <<'EOF'
\set uid random(1, :nu)
SELECT quote_literal(email) AS e FROM users WHERE id = :uid \gset
SELECT id, plan, is_active FROM users WHERE email = :e;
EOF
cat > $W/c02_myorders.sql <<'EOF'
\set uid random(1, :nu)
SELECT id, status, total_cents, created_at FROM orders WHERE user_id = :uid ORDER BY created_at DESC LIMIT 20;
EOF
cat > $W/c03_day.sql <<'EOF'
\set rid random(1, :no)
SELECT quote_literal((created_at AT TIME ZONE 'UTC')::date::text) AS d FROM orders WHERE id = :rid \gset
SELECT count(*), sum(total_cents) FROM orders WHERE created_at::date = :d::date;
EOF
{
  echo '\set o random(1, :ni - 20)'
  echo 'SELECT id, user_id, status, total_cents FROM orders WHERE id BETWEEN :o AND :o + 19;'
  i=0; while [ $i -lt 20 ]; do
    echo "SELECT product_id, quantity, unit_price_cents FROM order_items WHERE order_id = :o + $i;"
    i=$((i + 1)); done
} > $W/c04_pick_list.sql
cat > $W/c05_offset.sql <<'EOF'
\set o random(0, 400000)
SELECT id, created_at, total_cents FROM orders ORDER BY created_at DESC, id DESC OFFSET :o LIMIT 50;
EOF
cat > $W/c06_hot_users.sql <<'EOF'
\set uid random(1, :nu)
SELECT id, plan FROM users WHERE id = :uid;
EOF
cat > $W/migrate.sh <<'EOF'
#!/bin/sh
# The "routine" migration the platform team runs. Edit this file to fix C06. $PSQL is exported by c06.sh.
$PSQL -c "ALTER TABLE users ADD COLUMN marketing_opt_in boolean"
EOF
cat > $W/c07_dash.sql <<'EOF'
SELECT tier, count(*), avg(hits) FROM sessions GROUP BY tier;
EOF
cat > $W/c07_churn.sql <<'EOF'
\set u random(1, :ns)
UPDATE sessions SET hits = hits + 1, last_seen_at = now() WHERE user_id = :u;
EOF
cat > $W/c08_hold_screen.sql <<'EOF'
SELECT id, user_id, total_cents, created_at FROM orders WHERE status = 'on_hold' ORDER BY created_at DESC LIMIT 20;
EOF
cat > $W/c09_oncall.sql <<'EOF'
\set t random(1, 200)
\set m random(1, 4)
BEGIN;
SELECT count(*) AS n FROM oncall WHERE team = :t AND on_call \gset
\if :n >= 2
SELECT pg_sleep(0.005);   -- the call to the paging service
UPDATE oncall SET on_call = false WHERE team = :t AND member = :m;
\endif
COMMIT;
EOF
cat > $W/c10_storm.sql <<'EOF'
\set a random(1, 99000)
SELECT count(*) FROM products WHERE id BETWEEN :a AND :a + 99;
SELECT pg_sleep(0.03);    -- 30 ms of "application work" while holding the connection
EOF
cat > $W/floor.sql <<'EOF'
SELECT 1;
EOF
cat > $W/ins_orders.sql <<'EOF'
\set u random(1, :nu)
INSERT INTO orders (id, user_id, status, total_cents, currency, created_at)
VALUES (nextval('clinic_orders_seq'), :u, 'pending', 1000, 'USD', now());
EOF

echo "== defect fingerprints (all of these should look wrong)"
$PSQL -tA <<'SQL'
SELECT 'orders indexes: ' || string_agg(indexrelid::regclass::text, ', ') FROM pg_index WHERE indrelid = 'orders'::regclass;
SELECT 'sessions heap: ' || pg_size_pretty(pg_relation_size('sessions')) || ', live rows ' || (SELECT count(*) FROM sessions);
SELECT 'orders n_mod_since_analyze: ' || n_mod_since_analyze FROM pg_stat_user_tables WHERE relname = 'orders';
SELECT 'on_hold in pg_stats MCV: ' || coalesce((SELECT 'on_hold' = ANY (most_common_vals::text::text[]) FROM pg_stats WHERE tablename = 'orders' AND attname = 'status')::text, 'no stats');
SQL
echo "seeded. Next: sh clinic/bench.sh <c01..c10|ins> baseline"
```

```sh
HOLD=500000 SESSIONS=300000 sh clinic/seed.sh        # full path, 2 to 6 minutes
```

Then record the data fingerprint that CR6 compares against at the end:

```sh
$PSQL -tA -c "SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM order_items), (SELECT count(*) FROM sessions), (SELECT count(*) || ',' || sum(total_cents) FROM orders)" | tee clinic/data-fingerprint.txt
```

The workload scripts it writes are the "application": `c04_pick_list.sql`, `c05_offset.sql` and `c09_oncall.sql` contain application-side defects, and `migrate.sh` is the platform team's migration. Editing them is part of the fix for those cases. For the other cases, the fix belongs in the database and the script must not change.

### 4.5 The benchmark driver and the acceptance script

`bench.sh <case> [label]` pushes the workload files into the container, runs one `pgbench` case open loop (`-R`) with `-l` logs, computes percentiles from the per-transaction log (service time plus schedule lag, so queueing is visible), appends a `RESULT` line to `clinic/results/summary.txt` and keeps the raw pgbench output in `clinic/results/<case>-<label>.raw`. `accept.sh` runs every case with the label `accept` and checks the budgets of section 6.

Save as `clinic/bench.sh`:

```sh
#!/bin/sh
# clinic/bench.sh <c01..c10|c07c|ins> [label]     one measured run of one case; prints a RESULT line.
# Env: EXEC (how to run commands in the Postgres container), PGB_HOST/PGB_PORT (route pgbench through a proxy
# or pooler), CONN=reuse (c10: stop reconnecting per transaction), TRIES (c09: pgbench --max-tries).
set -eu
ID=${1:?usage: bench.sh <case> [label]}; LABEL=${2:-run}
EXEC=${EXEC:-docker compose -f infra/compose/postgres.yml exec -T postgres}
PSQL="$EXEC psql -U app -d app -v ON_ERROR_STOP=1 -q"
W=clinic/workload; R=clinic/results; mkdir -p $R
OUT=$R/$ID-$LABEL
NU=$($PSQL -tAc "SELECT count(*) FROM users")
NO=$($PSQL -tAc "SELECT max(id) FROM orders WHERE id < 2000000000")
NI=$($PSQL -tAc "SELECT max(order_id) FROM order_items")
NS=$($PSQL -tAc "SELECT count(*) FROM sessions")
HP=""; [ -n "${PGB_HOST:-}" ] && HP="-h $PGB_HOST -p ${PGB_PORT:-5432}"
for f in $W/*.sql; do $EXEC sh -c "mkdir -p /tmp/clinic && cat > /tmp/clinic/$(basename $f)" < $f; done
pgb() { $EXEC env PGPASSWORD=app pgbench -U app -d app -n -M simple $HP \
          -D nu=$NU -D no=$NO -D ni=$NI -D ns=$NS "$@"; }
# per-transaction latency in ms from pgbench -l logs (service time + schedule lag when -R is used)
collect() {
  $EXEC sh -c 'cat /tmp/lg.*; rm -f /tmp/lg.*' \
  | awk '$3 != "failed" { printf "%.3f\n", ($3 + (NF >= 7 ? $7 : 0)) / 1000 }' | sort -n \
  | awk '{ a[NR] = $1 } END { if (NR == 0) { print "n=0 p50=0 p99=0 max=0"; exit }
           i = int(NR * 0.5) + 1; if (i > NR) i = NR; j = int(NR * 0.99) + 1; if (j > NR) j = NR;
           printf "n=%d p50=%.2f p99=%.2f max=%.2f\n", NR, a[i], a[j], a[NR] }'
}
run() {
  $EXEC sh -c 'rm -f /tmp/lg.*'
  $PSQL -c "SELECT pg_stat_statements_reset()" >/dev/null 2>&1 || true
  pgb -l --log-prefix=/tmp/lg "$@" > $OUT.raw 2>&1 || true
  STATS=$(collect)
}
emit() { echo "RESULT $ID $LABEL $STATS $*" | tee -a $R/summary.txt; }
tps() { grep -E '^tps = ' $OUT.raw | sed 's/ (.*//; s/tps = //; s/ //g' | head -1; }
failed() { sed -n 's/^number of failed transactions: \([0-9]*\).*/\1/p' $OUT.raw | head -1; }

case $ID in
floor) run -f /tmp/clinic/floor.sql -c 8 -j 4 -T 30 -R 300; emit ;;
c01) run -f /tmp/clinic/c01_email.sql -c 8 -j 4 -T 30 -R 300; emit ;;
c02) run -f /tmp/clinic/c02_myorders.sql -c 8 -j 4 -T 30 -R 300; emit ;;
c03) run -f /tmp/clinic/c03_day.sql -c 4 -j 2 -T 30 -R 50; emit ;;
c04) run -f /tmp/clinic/c04_pick_list.sql -c 8 -j 4 -T 30 -R 200
     N=${STATS#n=}; N=${N%% *}
     CALLS=$($PSQL -tAc "SELECT coalesce(sum(calls), 0) FROM pg_stat_statements WHERE query ~ 'order_items|FROM orders'")
     emit "stmts_per_txn=$(awk -v c=$CALLS -v n=$N 'BEGIN { printf "%.1f", (n ? c / n : 0) }')" ;;
c05) run -f /tmp/clinic/c05_offset.sql -c 4 -j 2 -T 30 -R 100; emit ;;
c06) $PSQL -c "ALTER TABLE users DROP COLUMN IF EXISTS marketing_opt_in"
     export PSQL
     ( sleep 3; $PSQL -c "BEGIN; SELECT count(*) FROM users; SELECT pg_sleep(25); COMMIT" >/dev/null ) &
     ( sleep 8; sh $W/migrate.sh > $OUT.migrate.log 2>&1; echo "migrate_exit=$? t=$(date +%s)" >> $OUT.migrate.log ) &
     ( sleep 15; $PSQL -c "SELECT pid, state, wait_event_type AS wt, wait_event AS we, now() - xact_start AS xact_age, left(query, 60) AS query FROM pg_stat_activity WHERE datname = 'app' AND pid <> pg_backend_pid() AND state <> 'idle' ORDER BY xact_start" > $OUT.activity.txt 2>&1 ) &
     run -f /tmp/clinic/c06_hot_users.sql -c 8 -j 2 -T 40 -R 200
     wait; emit "migrate=$(grep -o 'migrate_exit=[0-9]*' $OUT.migrate.log | head -1)" ;;
c07) run -f /tmp/clinic/c07_dash.sql -c 2 -j 1 -T 30 -R 5
     RATIO=$($PSQL -tAc "SELECT round(pg_relation_size('sessions')::numeric / ($NS * 140), 2)")
     emit "size_ratio=$RATIO" ;;
c07c) S0=$($PSQL -tAc "SELECT pg_relation_size('sessions')")
     run -f /tmp/clinic/c07_churn.sql -c 8 -j 4 -T 120 -R 2000
     S1=$($PSQL -tAc "SELECT pg_relation_size('sessions')")
     emit "growth_pct=$(awk -v a=$S0 -v b=$S1 'BEGIN { printf "%.1f", (b - a) * 100 / a }') tps=$(tps)" ;;
c08) run -f /tmp/clinic/c08_hold_screen.sql -c 2 -j 1 -T 30 -R 20; emit ;;
c09) $PSQL -c "UPDATE oncall SET on_call = true"
     run -f /tmp/clinic/c09_oncall.sql -c 16 -j 4 -t 2000 --max-tries=${TRIES:-1}
     V=$($PSQL -tAc "SELECT count(*) FROM teams t WHERE NOT EXISTS (SELECT 1 FROM oncall o WHERE o.team = t.team AND o.on_call)")
     emit "violations=$V failed=$(failed)" ;;
c10) rm -f $OUT.stop $OUT.srvmax
     ( m=0; while [ ! -f $OUT.stop ]; do
         c=$($PSQL -tAc "SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND datname = 'app' AND pid <> pg_backend_pid()" 2>/dev/null || echo 0)
         if [ "${c:-0}" -gt "$m" ]; then m=$c; echo $m > $OUT.srvmax; fi; sleep 0.5; done ) &
     SAMPLER=$!
     if [ "${CONN:-new}" = reuse ]; then CFLAG=""; else CFLAG="-C"; fi
     run -f /tmp/clinic/c10_storm.sql $CFLAG -c 180 -j 4 -T 30 -R 600
     touch $OUT.stop; wait $SAMPLER || true; rm -f $OUT.stop
     ERR=$(grep -c -E 'too many clients|FATAL|error' $OUT.raw || true)
     emit "srv_max=$(cat $OUT.srvmax 2>/dev/null || echo 0) errors=$ERR" ;;
ins) run -f /tmp/clinic/ins_orders.sql -c 8 -j 4 -T 30
     $PSQL -c "DELETE FROM orders WHERE id >= 2000000000"
     emit "tps=$(tps)" ;;
*) echo "unknown case $ID" >&2; exit 2 ;;
esac
echo "(raw pgbench output: $OUT.raw)"
```

Save as `clinic/accept.sh`:

```sh
#!/bin/sh
# clinic/accept.sh: measure every case (label "accept") and compare with the budgets of section 6.
#   SCALE=2 multiplies the latency budgets (slower machine; justify it in the postmortem).
#   CASES="c01 c09" runs a subset. Exit status 0 only if everything passes.
#   c10 is measured against whatever endpoint PGB_HOST/PGB_PORT point at.
SCALE=${SCALE:-1}; CASES=${CASES:-c01 c02 c03 c04 c05 c06 c07 c07c c08 c09 c10 ins}
FAIL=0
val() { echo "$1" | tr ' ' '\n' | sed -n "s/^$2=//p" | head -1; }
chk() {   # chk <case> <metric> <op> <limit> <result line>
  v=$(val "$5" "$2"); l=$4
  case $2 in p50|p99|max) l=$(awk -v l="$4" -v s="$SCALE" 'BEGIN { print l * s }') ;; esac
  if awk -v v="${v:-999999}" -v l="$l" "BEGIN { exit !(v $3 l) }"; then
    echo "PASS $1 $2=$v (need $3 $l)"; else echo "FAIL $1 $2=${v:-missing} (need $3 $l)"; FAIL=1; fi
}
for c in $CASES; do
  line=$(sh clinic/bench.sh $c accept 2>&1 | grep '^RESULT' | tail -1)
  [ -n "$line" ] || { echo "FAIL $c produced no RESULT line"; FAIL=1; continue; }
  case $c in
  c01|c02) chk $c p99 "<=" 10 "$line" ;;
  c03)     chk $c p99 "<=" 40 "$line" ;;
  c04)     chk $c p99 "<=" 20 "$line"; chk $c stmts_per_txn "<=" 2 "$line" ;;
  c05)     chk $c p99 "<=" 20 "$line" ;;
  c06)     chk $c p99 "<=" 250 "$line"; chk $c max "<=" 1000 "$line"
           case "$line" in *migrate_exit=0*) echo "PASS $c migration completed" ;; *) echo "FAIL $c migration did not complete"; FAIL=1 ;; esac ;;
  c07)     chk $c p99 "<=" 100 "$line"; chk $c size_ratio "<=" 2.0 "$line" ;;
  c07c)    chk $c p99 "<=" 10 "$line"; chk $c growth_pct "<=" 15 "$line" ;;
  c08)     chk $c p99 "<=" 15 "$line" ;;
  c09)     chk $c violations "==" 0 "$line"; chk $c failed "==" 0 "$line"; chk $c p99 "<=" 60 "$line" ;;
  c10)     chk $c p99 "<=" 150 "$line"; chk $c srv_max "<=" 40 "$line"; chk $c errors "==" 0 "$line" ;;
  ins)     base=$(grep '^RESULT ins baseline' clinic/results/summary.txt | tail -1 | sed 's/.*tps=//')
           [ -n "$base" ] || { echo "FAIL ins: no 'baseline' run recorded (run bench.sh ins baseline BEFORE fixing)"; FAIL=1; continue; }
           chk $c tps ">=" "$(awk -v b="$base" 'BEGIN { printf "%.0f", b * 0.8 }')" "$line" ;;
  esac
done
[ $FAIL -eq 0 ] && echo "ALL BUDGETS MET" || echo "BUDGETS MISSED"
exit $FAIL
```

Record the environment floor and the baselines before changing anything. These runs take about 8 minutes in total; the `ins` baseline is mandatory because `accept.sh` compares against it:

```sh
sh clinic/bench.sh floor baseline
for c in c01 c02 c03 c04 c05 c06 c07 c07c c08 c09 c10 ins; do sh clinic/bench.sh $c baseline; done
```

Run `bench.sh floor` again through anything you add to the path (the proxy in C04, PgBouncer in C10): a `SELECT 1` at 300 rps tells you what the environment itself costs, and a budget below the floor is unreachable.

Two more helpers you will use constantly:

```sh
$PSQL -c "SELECT calls, round(total_exec_time::numeric) AS ms, rows, left(query, 90) FROM pg_stat_statements ORDER BY total_exec_time DESC LIMIT 10"
$PSQL -c "SELECT pg_stat_statements_reset()"
```

## 5. The ten cases

Each ticket gives the symptom exactly as it arrived. The workload file and the budget are in the table. How to diagnose is up to you; the answer key at the end of Part A is collapsed on purpose. Write your hypothesis in the postmortem before you open it.

| Case | Ticket (symptom as reported) | Workload | Kind |
|---|---|---|---|
| C01 | "Support's find-customer-by-email screen takes seconds." | `c01_email.sql`, 300 rps | slow query |
| C02 | "The 'My orders' page is slow for everyone. The DBA says orders has an index on user_id." | `c02_myorders.sql`, 300 rps | slow query |
| C03 | "The ops 'orders on a given day' report times out when several people open it." | `c03_day.sql`, 50 rps | slow query |
| C04 | "The warehouse pick-list page makes 21 database calls and its p99 is bad whenever the network is not perfect." | `c04_pick_list.sql`, 200 pages/s | slow query (pattern) |
| C05 | "The admin order list gets slower the further you page, and stalls on the last pages." | `c05_offset.sql`, 100 rps | slow query (pattern) |
| C06 | "The routine migration froze the whole site for about twenty seconds, and nobody ran anything heavy." | `c06_hot_users.sql` at 200 rps plus `migrate.sh` and a reporting session | hot, contended |
| C07 | "The sessions dashboard and the session heartbeat both got slower every month. Last year somebody turned autovacuum off for that table during a migration." | `c07_dash.sql`, `c07_churn.sql` | hot, contended |
| C08 | "The ops 'newest held orders' screen was instant until the fraud team put a batch on hold last night." | `c08_hold_screen.sql`, 20 rps | slow query (plan flip) |
| C09 | "Twice this quarter a team ended up with nobody on call, although the code checks that at least one person stays on call." | `c09_oncall.sql`, 16 clients | hot, contended (correctness) |
| C10 | "On deploy day the database refuses connections and the app times out, even though the queries are trivial." | `c10_storm.sql`, 600 tps from 180 app instances | hot, contended |

Representative statements, to `EXPLAIN` by hand (pick literals that exist, for example `SELECT email FROM users WHERE id = 1234567`):

```sql
-- C01  SELECT id, plan, is_active FROM users WHERE email = '<an existing email>';
-- C02  SELECT id, status, total_cents, created_at FROM orders WHERE user_id = 1234 ORDER BY created_at DESC LIMIT 20;
-- C03  SELECT count(*), sum(total_cents) FROM orders WHERE created_at::date = '<a day that exists>'::date;
-- C05  SELECT id, created_at, total_cents FROM orders ORDER BY created_at DESC, id DESC OFFSET 300000 LIMIT 50;
-- C08  SELECT id, user_id, total_cents, created_at FROM orders WHERE status = 'on_hold' ORDER BY created_at DESC LIMIT 20;
```

Case notes, only what you need to run each reproduction:

* **C04** hides unless a network sits between app and database (on a Unix socket 21 statements cost a few ms). Run the benchmark through the fault-injecting proxy and calibrate with the floor first:
  ```sh
  $SDM proxy --listen :5439 --upstream localhost:5432 --admin :5440 &
  curl -s -X POST localhost:5440/faults -d '{"latency_ms": 1}'
  export PGB_HOST=host.docker.internal PGB_PORT=5439       # on Linux Docker: add --add-host=host.docker.internal:host-gateway to the postgres service, or use the host's bridge IP
  sh clinic/bench.sh floor proxy; sh clinic/bench.sh c04 baseline-proxy
  ```
  Measure the round trip yourself (the floor's p50) and record it; `unset PGB_HOST PGB_PORT` when you are done so later cases go back to the Unix socket; the budget applies at whatever RTT you use, and `stmts_per_txn` is enforced regardless.
* **C06** is orchestrated by `bench.sh c06`: a reporting session opens at t=3 s and stays in its transaction for 25 s, `migrate.sh` starts at t=8 s, a snapshot of `pg_stat_activity` is saved at t=15 s to `clinic/results/c06-<label>.activity.txt`, and the hot read runs for 40 s. The migration must eventually complete (`migrate_exit=0`).
* **C07** has two measurements: `c07` (dashboard latency and heap size relative to the live data) and `c07c` (two minutes of heartbeat updates at 2,000 per second: latency and heap growth).
* **C09** is a correctness case: after the run, `violations` counts teams with nobody on call (must be 0) and `failed` counts transactions that failed after all retries (must be 0). `TRIES=50 sh clinic/bench.sh c09 x` enables pgbench's retry of serialization failures; the `sleep` in the script models a call to a paging service.
* **C10** runs `-C` (a new connection per transaction, like a deploy-time storm of short-lived workers) from 180 clients, and a sampler records the peak number of server-side client connections. To change the endpoint, set `PGB_HOST`/`PGB_PORT`. Appendix A shows how to run PgBouncer next to this stack.

### 5.1 Rules of engagement

1. Diagnose before fixing. For every case, write down the hypothesis and the one query or view that confirms it (`EXPLAIN (ANALYZE, BUFFERS)`, `pg_stat_statements`, `pg_locks`, `pg_stat_activity`, `pg_stat_user_tables`, `pg_stat_user_indexes`, `pg_stats`) before you change anything.
2. One change at a time, then re-measure. If a change does not help, keep the failed attempt and its numbers: they are required material for the postmortem.
3. Prefer the smallest fix that meets the budget and costs the least on the write path. At 20 M rows a plain `CREATE INDEX` blocks writes for minutes: use `CREATE INDEX CONCURRENTLY` and say so in the fix script.
4. Every fix goes into `clinic/fixes/Cxx.sql` or `Cxx.sh` as you go (CR3); do not fix by hand and reconstruct later.
5. Capture evidence in the same session as the measurement: `clinic/evidence/Cxx/before.txt` is taken before the first change, `after.txt` after the last.
6. Fixing one case can change another's plan (indexes are shared). Re-run `accept.sh` after each fix, not only at the end.

## 6. Budgets (the SLOs of Part A)

Latency budgets are p99 over a 30 s open-loop run on the reference machine, multiplied by `SCALE`. They are enforced by `accept.sh`. "Smoke" means the 200k rehearsal: a case that fails its budget on the baseline at 200k rows should, after the fix, pass it.

| Case | Metric | Budget | Baseline smoke (200k rows, this author's laptop) |
|---|---|---|---|
| C01 | p99 at 300 rps | at most 10 ms | 7 ms (only 20k users; at 2 M users a sequential scan costs far more) |
| C02 | p99 at 300 rps | at most 10 ms | 290 ms |
| C03 | p99 at 50 rps | at most 40 ms | 35 ms (at 20 M rows: expect hundreds of ms) |
| C04 | `stmts_per_txn`; p99 at 200 pages/s | at most 2; at most 20 ms (at the RTT you recorded) | 21.0; 9 ms (no proxy) |
| C05 | p99 at 100 rps | at most 20 ms | 37 ms (offsets up to 400,000 of 200,000 rows; at 20 M rows far worse) |
| C06 | p99 and max of hot reads during the migration; migration | p99 at most 250 ms, max at most 1,000 ms, `migrate_exit=0` | p99 39,000 ms |
| C07 | p99 of dashboard; `size_ratio` (heap bytes over 140 B x live rows) | at most 100 ms; at most 2.0 | 59 ms; 13.1 |
| C07c | p99 of heartbeat updates; heap growth over 2 min | at most 10 ms; at most 15 percent | p99 564 ms (smoke, 20 s run) |
| C08 | p99 at 20 rps | at most 15 ms | 11 ms at smoke; plan estimate `rows=1` versus 5,000 actual |
| C09 | `violations`; `failed`; p99 | 0; 0; at most 60 ms | `violations=5` |
| C10 | p99 at 600 tps; peak server connections; errors | at most 150 ms; at most 40; 0 | p99 7,500 ms; 167 connections |
| ins | insert throughput | at least 80 percent of your `baseline` | 10,300 tps (smoke) |

Some baselines pass at 200k rows because 200k rows is small (C01, C03, C08): that is why you must measure on the full dataset and why the plan (the estimate `rows=1`, the `Seq Scan` on `users`) is the diagnosis evidence, not only the latency. On the full dataset your baselines for C01 to C03, C05, C08 should miss their budgets by one to three orders of magnitude; if they do not, check that `seed.sh` completed and that you loaded the full path.

## 7. Evidence protocol

For each case `Cxx`, `clinic/evidence/Cxx/` contains:

* `hypothesis.md`: three lines: symptom, suspected mechanism, the check that would falsify it.
* `before.txt` and `after.txt`: the full `EXPLAIN (ANALYZE, BUFFERS)` output (query cases), or the `pg_stat_activity`/`pg_locks` snapshot (C06), `pg_stat_user_tables` plus `pg_relation_size` (C07), `pg_stats` and `pg_stat_user_tables.n_mod_since_analyze` (C08), the invariant query result (C09), the connection counts (C10). Run each plan twice and keep the second (warm) unless the case is about cold reads; say which.
* `bench-before.txt` and `bench-after.txt`: the `RESULT` lines from `summary.txt`.
* A "reading" paragraph in the postmortem: the three numbers that matter in the plan (estimated versus actual rows at the first diverging node, buffers, execution time) and how they changed.

A fix without a before and after is not a fix for grading purposes.

## 8. Part A milestones

| # | Milestone | Done when |
|---|---|---|
| A0 | Setup | Counts match section 4; `seed.sh` printed all four fingerprints (four indexes on `orders` including `orders_created_user`; `sessions` heap is 10x or more its live size; `n_mod_since_analyze` of `orders` equals `HOLD`; `on_hold` is not in the MCV list); 13 `baseline` RESULT lines exist; `data-fingerprint.txt` holds `count(*)`, `sum(total_cents)` of orders and the counts of the other tables. |
| A1 | Index-shaped defects | C01, C02 and C03 pass `accept.sh` with evidence; `fixes/C01.sql`, `C02.sql`, `C03.*` exist; the write-cost table has one row per index added or dropped. |
| A2 | Access-pattern defects | C04 and C05 pass; the rewritten workload scripts return the same rows as the originals (equivalence query for three cursors saved in evidence). |
| A3 | Planner and storage | C08 and C07 (both `c07` and `c07c`) pass; the cause of each is explained with a catalog query, and the future-proofing setting (per-table autovacuum or analyze thresholds) is in the fix script. |
| A4 | Locks and correctness | C06 passes with the migration completing; C09 passes with zero violations under two different fixes (each recorded, one chosen with reasons). |
| A5 | Connections | C10 passes: at most 40 server connections, zero errors, p99 within budget; the pool size is derived (Little's law) in the postmortem. |
| A6 | Budgets and write cost | `accept.sh` prints `ALL BUDGETS MET`; `ins` at least 80 percent of baseline; the CR6 data-fingerprint matches. |
| A7 | Replay | Fresh database, load, `seed.sh`, then `clinic/fixes/*` in order, then `TRIES=50 sh clinic/accept.sh` passes. Record the commands in `clinic/replay.md`. |
| A8 | Postmortem | Section 11 complete for all ten cases; reviewed against the rubric. |

## 9. Part A acceptance

```sh
TRIES=50 SCALE=1 sh clinic/accept.sh          # or CASES="c01 c02" for a subset
```

It exits 0 only if every check prints PASS. Beyond it, you must be able to demonstrate these without notes (reviewers will ask):

1. Which single `pg_stat_statements` row would have flagged each case in production, and which was invisible there (hint: one case is not a slow statement at all).
2. For each index you added: its size, the number of rows inserted per second you lost, and the query that needs it. For each index you dropped: the `idx_scan` evidence that nothing used it.
3. The exact lock modes in the C06 queue, in order of arrival, and why a reader queues behind a waiting `ACCESS EXCLUSIVE` request.

## 10. Part A stretch goals

* **S-A1: prove it with a 100 M-row run** of C02 and C05 (Stretch path of the labs' volume table) and plot latency versus offset and versus table size.
* **S-A2: covering index for C01/C02** with `INCLUDE`, with the index-only scan proof (`Heap Fetches` after `VACUUM`) and the write cost.
* **S-A3: partial index for C08** (`WHERE status = 'on_hold'`), and a comparison with simply running `ANALYZE`: which is more robust to the next batch, and what does each cost?
* **S-A4: an alert for each defect.** For each of the ten cases write the monitoring query (`pg_stat_user_tables.n_dead_tup` ratio, `n_mod_since_analyze`, oldest `xact_start`, waiting lock count, connection count versus `max_connections`, statements per transaction) and the threshold you would page on. Trigger each from the seed and show it fires.
* **S-A5: partition `orders` by month** and re-run every case; which cases improve, which regress (Lab 11).
* **S-A6: a regression suite.** Turn `accept.sh` into something a CI job could run against a pull request that adds an index or a migration.

## 11. Part A postmortem template

Save as `postmortem.md`. One section per case, plus the cross-cutting sections. Keep each case to half a page and use numbers.

```markdown
# Postmortem: the Monday clinic

## Summary
Three sentences: what was wrong, what you changed, what the write-side cost was. Path (sdm or SQL), HOLD, SESSIONS, SCALE, machine.

## Timeline (what you did, in order, with timestamps from your shell history)

## Case Cxx: <title>        (repeat for C01..C10)
| Field | Value |
|---|---|
| Symptom and budget | |
| Hypothesis written before measuring | |
| Evidence that confirmed it (query, key lines of the plan or snapshot) | |
| Root cause (mechanism, not "it was slow") | |
| Fix (link to fixes/Cxx.*) and why this one | |
| Alternatives considered and why rejected (with numbers if you measured) | |
| Tried and did NOT work (what, why you expected it to, what happened) | |
| Before / after (p99, buffers, rows examined, estimate vs actual) | |
| Write-side cost (index MB, tps lost, lock levels held and for how long) | |
| Why it was not caught earlier, and the guard that would catch it next time | |

## Cross-cutting
* Index inventory on orders: before, after, size in MB each, justification of each (CR5).
* Which defects interact (shared indexes, shared lock queues), and in what order you would apply the fixes in production.
* The insert-throughput table: baseline, after each fix, final.
* What you would monitor (S-A4) and the alert thresholds.
* Open questions and what you did not verify.
```

<details>
<summary>Answer key for Part A: open only after writing your own diagnoses</summary>

| Case | Root cause | Signature in the evidence | Fix(es) | Traps |
|---|---|---|---|---|
| C01 | No index on `users(email)`. | `Parallel Seq Scan on users`, `Rows Removed by Filter` about 2 M, buffers equal to the heap size. | `CREATE INDEX CONCURRENTLY users_email ON users (email)` (unique if emails are unique and you have verified it). | `lower(email)` indexes do not match the query. A plain index build blocks writes. |
| C02 | `orders_created_user (created_at, user_id)` has the equality column second; the leading column is unconstrained, so it cannot seek on `user_id`. | A scan of the whole index or heap with `user_id` as a filter, or a seq scan; `Rows Removed by Filter` huge. | `CREATE INDEX CONCURRENTLY orders_user_created ON orders (user_id, created_at DESC)`, then drop `orders_created_user` after checking `pg_stat_user_indexes.idx_scan` and the other cases' plans. | Net index count on orders: add one, drop one. C08's plan used the wrong-order index before the drop; re-check C08. |
| C03 | `created_at::date = d` wraps the indexed column in a cast: the predicate is not sargable. | `Seq Scan` or a full index scan with `Filter: ((created_at)::date = ...)`. | `created_at >= d AND created_at < d + 1` (use `orders_created_id`). An index on `(created_at::date)` is rejected by Postgres: `timestamptz::date` is only STABLE (depends on `TimeZone`), so it cannot be indexed. | `AT TIME ZONE 'UTC'` expression indexes work but cost write amplification you do not need. |
| C04 | N+1: one query for the page, then 20 queries, one per order. | `stmts_per_txn=21.0`; 21 `pg_stat_statements` rows with `calls` 20x higher; latency is dominated by round trips (compare with the floor). | One join (`orders JOIN order_items`) or `order_id BETWEEN ... ` in one statement; statements per page 1 or 2. | On a Unix socket the defect hides; measure through the 1 ms proxy. |
| C05 | `OFFSET` with a large offset discards rows after fetching them. | `Limit` over an `Index Scan` whose actual rows is `offset + 50`; time linear in the offset; buffers grow. | Keyset pagination on `(created_at, id)`: `WHERE (created_at, id) < (cursor) ORDER BY created_at DESC, id DESC LIMIT 50`, using `orders_created_id`. | Without the `id` tie-break pages skip or repeat rows with equal timestamps. Keyset cannot jump to page N: say so. |
| C06 | A long transaction holds `ACCESS SHARE` on `users`; the migration requests `ACCESS EXCLUSIVE` and waits; every later reader queues behind the waiting request. | `pg_stat_activity`: `ALTER TABLE` and all readers with `wait_event_type = Lock`, one session `Timeout/PgSleep` in an old transaction; `pg_locks` shows `granted = false`. | `SET lock_timeout` (100 ms or so) and retry the DDL in a loop with a pause; check for old transactions first; run reports with `statement_timeout` or on a replica. | `ADD COLUMN` without default is instant once it has the lock: the wait is the entire problem. `idle_in_transaction_session_timeout` does not help (the session is active). |
| C07 | `autovacuum_enabled = false` plus updates of an indexed column (`last_seen_at`) that defeat HOT: every update leaves a dead tuple and a dead index entry that nobody removes. | `n_dead_tup` large, `last_autovacuum` null, `n_tup_hot_upd` about 0, heap 10x+ the live data, `idx_scan = 0` on `sessions_last_seen`. | Drop the unused index, `ALTER TABLE sessions SET (autovacuum_enabled = true, autovacuum_vacuum_scale_factor = 0.02, fillfactor = 70)`, `VACUUM FULL` once under `lock_timeout` (it takes `ACCESS EXCLUSIVE` and rewrites the table) in a window. | Plain `VACUUM` does not shrink the file. Fillfactor only applies to pages written after the setting; the rewrite applies it. In-page pruning limits heap growth under churn but not the damage already done. |
| C08 | Statistics are stale: the batch of `on_hold` rows (2.5 percent of the table) is not in `pg_stats`, so the planner estimates `rows=1`, prefers the status index plus a top-N sort of the whole batch over a backward walk of the `created_at` index. Autovacuum's analyze threshold (10 percent of 20 M = 2 M changes) was not reached. | `rows=1` versus `rows=500000` at the scan node; `n_mod_since_analyze` equal to `HOLD`. | `ANALYZE orders` now; `ALTER TABLE orders SET (autovacuum_analyze_scale_factor = 0.005)` (or call `ANALYZE` at the end of the batch job). | `CREATE STATISTICS` is not the issue; the planner knows nothing about the new value at all. |
| C09 | Write skew: two transactions each see two people on call and each takes a different person off call; neither writes a row the other read-checked. READ COMMITTED (the default) and REPEATABLE READ both allow it. | `violations > 0` after the run; trace of two interleaved sessions in Lab 7 style. | (a) `SELECT 1 FROM teams WHERE team = :t FOR UPDATE` first (serializes per team); (b) `BEGIN ISOLATION LEVEL SERIALIZABLE` plus retry on SQLSTATE 40001 (`--max-tries`). | `FOR UPDATE` on the `oncall` rows you counted does not help for the other member's row you did not lock; lock the parent. SSI needs retry logic or you trade anomalies for errors. |
| C10 | A new connection per transaction from 180 workers: each costs a process fork and authentication; peak server connections near `max_connections` (200); latency is connection setup and queueing. | `srv_max` close to 170 to 200; `average connection time` in the pgbench output in the milliseconds; throughput and p99 collapse. | A transaction pooler (PgBouncer, `default_pool_size` 30, which serves 600 tps x 30 ms = 18 busy connections at 60 percent utilization); app-side pools sized the same way. | Do not raise `max_connections`. Transaction pooling breaks session state (`SET`, advisory locks, prepared statements in some versions). |

</details>


---

# Part B: a tiny key-value store with a WAL

## 12. The contract

You build one executable, `kvd`, in any language. The tests find it through `KVD=/absolute/path/to/kvd`. Everything below is observable from outside: command line, HTTP, the bytes of `wal.log`, and exit codes.

### 12.1 Command line and HTTP

```
kvd serve  --dir DIR --port PORT [--fsync always|interval:MS|never]    # default: always; binds 127.0.0.1
kvd verify --dir DIR                                                   # offline: scan wal.log, never modifies it
kvd dump   --dir DIR                                                   # offline: live keys as "key<TAB>value" lines, sorted bytewise by key
```

| Request | Success | Other outcomes |
|---|---|---|
| `PUT /kv/{key}` body = value | 204 (after the acknowledgement rule of 12.3) | 400 bad key, 413 value over 1,048,576 bytes (nothing stored, nothing logged) |
| `GET /kv/{key}` | 200 and the value bytes | 404 absent, 400 bad key |
| `DELETE /kv/{key}` | 204, whether or not the key existed (a delete of a missing key is still logged) | 400 bad key |
| `GET /admin/stats` | 200 JSON, for example `{"keys":900,"last_seq":1100,"wal_bytes":38210,"synced_offset":38210,"fsync":"always","recovery_ms":4}` | |

Keys are `[A-Za-z0-9._-]` of 1 to 256 bytes. `dump` assumes values are printable text without tabs or newlines (the harness only uses such values).

On startup `serve` prints exactly one line to stderr before it listens, for example `recovered records=1100 truncated_bytes=0 last_seq=1100`, and exits with a non-zero status and a message naming the offset on corruption (KR9) or on a held lock (KR11).

### 12.2 Files and byte layout

Directory `DIR` contains `wal.log` and `LOCK` (an empty file you lock; stretch goals add more files). All integers are little-endian.

```
wal.log      = HEADER RECORD*
HEADER (16 bytes)    offset 0   8 bytes  ASCII "KVWAL001"
                     offset 8   8 bytes  u64 first_seq (always 1 in this version)
RECORD               offset +0  u32  len      length of BODY in bytes = 17 + klen + vlen
                     offset +4  u32  crc      CRC-32 (IEEE 802.3, reflected, poly 0xEDB88320, init and final xor 0xFFFFFFFF; the same
                                              CRC32 as zlib and gzip) computed over BODY
                     offset +8  BODY:
                                u64  seq      1, 2, 3, ... dense, no gaps
                                u8   op       1 = PUT, 2 = DELETE
                                u32  klen     1..256
                                u32  vlen     0..1048576 (0 for DELETE)
                                key[klen] value[vlen]
```

A PUT of `a` = `1` is therefore `8 + 17 + 1 + 1 = 27` bytes and the whole file after one write is `16 + 27 = 43` bytes (test T02 checks exactly this, including the CRC, using `gzip` as an independent CRC-32 implementation). A record is **valid** if its whole body is present, `len` is between 17 and 17 + 256 + 1,048,576, the CRC matches, `op` is 1 or 2, `len = 17 + klen + vlen`, and `seq` is exactly the previous `seq` plus one (the first record has `seq = first_seq`).

### 12.3 Fsync policies and the acknowledgement rule

| Policy | Ack is sent | Survives `kill -9` of the process | Survives power loss | Expected PUT latency |
|---|---|---|---|---|
| `always` | after `write` returned and `fsync`/`fdatasync` returned | yes | yes (if the disk honors flushes) | one flush: 0.1 to 1 ms on a good NVMe, 2 to 10 ms on cheaper SSDs, 8 to 20 ms on a spinning disk, and on macOS plain `fsync` does not flush the drive cache (`F_FULLFSYNC` does) |
| `interval:MS` | after `write` returned; a background thread calls `fsync` every MS ms | yes | no: lose up to MS ms of acknowledged writes | a `write` call: tens of microseconds |
| `never` | after `write` returned | yes | no: lose whatever the OS had not yet flushed (seconds to tens of seconds) | same |

The acknowledgement rule (KR6) for every policy: **the record is in the kernel (`write` returned) before the 2xx is sent.** Buffering inside your process (a user-space buffer, a buffered writer you forgot to flush) breaks this and is exactly what the `kill -9` harness catches: a killed process takes its user-space memory with it, but not the kernel's page cache.

Why `kill -9` alone is a weak test of durability: it kills the process, not the machine. Data that reached the page cache survives. So the harness cannot tell `always` from `never` by killing. Two things fill the gap:

1. `/admin/stats` exposes `synced_offset`, the byte offset up to which the log has been `fsync`ed (it is 16 after creating the file: the header is always synced, along with the directory entry). Test T06 then emulates power loss by truncating `wal.log` to `synced_offset` before the restart and asserts what each policy promises. This is a model of power loss, not a power loss: it assumes the disk persists exactly the synced prefix and nothing else; a real device may also persist some unsynced bytes, in any order, which is why recovery must tolerate garbage in the tail.
2. Stretch goal S6 (below) uses a real fault-injection device if you have a Linux VM.

### 12.4 Recovery rules

On startup, scan `wal.log` from byte 16:

1. Replay records while they are valid. Stop at the first invalid record or at end of file.
2. If bytes remain after the last valid record: search forward, at **every byte offset** after the invalid record's start, for a valid record (its CRC matches and its `seq` is greater than the last good one). If one exists, the log is **corrupt** (the damage is in the middle, data after it would be silently dropped): exit 3 without touching the file, naming the offset of the first invalid record. If none exists, the remaining bytes are a **torn tail**: truncate the file to the end of the last valid record (and `fsync` the truncation) before accepting writes.
3. Print the `recovered ...` line, then listen. `last_seq` continues from the last valid record.
4. A missing `wal.log` means a new store: create it with the header, `fsync` the file and the directory.
5. A file shorter than 16 bytes or with the wrong magic is not a store: exit 3.

Known limitation to discuss in your design document: with `interval` or `never`, a power loss can leave a hole (zeros) in the middle of the unsynced tail followed by later pages that did persist. Rule 2 classifies that as corruption and refuses to start. Real systems differ (some stop at the first bad record and accept the loss, some use a per-page format that makes holes detectable). State what you chose and why.

### 12.5 The verifier

`kvd verify` is your checksum tool: it re-reads every record, recomputes each CRC, checks `seq` density and prints one line: `OK records=N last_seq=S torn_tail_bytes=B` or `BAD offset=O reason=R` (R is `crc`, `length`, `seq` or `magic`). It never writes. Combined with `kvd dump | LC_ALL=C sort | cksum` (a state checksum you can compute independently in shell from the harness's own log of acknowledged operations) it gives two independent views: the log is well-formed, and its replay equals the model.

### 12.6 Architecture hints (not requirements)

A hash map from key to value in memory plus the log is enough. One mutex around "append record, update map" gives per-key linearizability. Your design document must say what happens to reads while a slow `fsync` holds the lock, and what group commit would change (S1). Read README 17.1 and 17.4 before you start.

## 13. Part B milestones

| # | Milestone | Done when |
|---|---|---|
| B1 | In-memory store behind the HTTP API | T01 passes. `kvd serve` ignores `--dir` for storage but creates the directory and the lock file. |
| B2 | WAL append and replay | T02 passes (byte-exact record, CRC cross-checked with gzip, 1,100-record restart, `verify` and `dump` output). |
| B3 | Torn tail and recovery line | T04 passes for every cut length including 1, 8 and `record length - 1`; an append after recovery survives a second crash. |
| B4 | The `kill -9` harness | T03 passes 30 rounds under rotating policies; T08 passes. You have also run T03 against a deliberately broken variant (buffer writes in user space under `never`, or acknowledge before `write`) and watched it fail: record the failure message. |
| B5 | Policies and stats | T06 passes; `synced_offset` and `wal_bytes` are updated under the same lock as the append so the invariant `synced_offset <= wal_bytes` holds at every observation. |
| B6 | Corruption and locking | T05 and T07 pass. |
| B7 | Performance | T09 meets KN1 to KN4 (with `SCALE` if justified) and you have a table of tps and p99 per policy. |
| B8 | Torture and write-up | T03 passes `ROUNDS=200` (about 25 minutes; run it overnight if you like); the design document has the failure analysis table with the "Tested?" column filled. |

## 14. Part B acceptance tests

The tests are bash scripts. Save them in a directory `kvtests/` next to each other (they find `lib.sh` and `model.awk` relative to themselves). Requirements on the host: bash, curl, awk, od, dd, gzip, cksum. `od -tu4` reads native byte order, so the byte-level checks assume a little-endian host (x86-64 and arm64 both are). Each script prints `PASS <name>` or `FAIL <name>: <reason>` and keeps its work directory on failure.

```sh
export KVD=/absolute/path/to/kvd
export SDM="$PWD/tools/target/release/sdm"      # only T09 needs it
cd kvtests && for t in t01_api t02_format t04_torn_tail t05_corruption t06_fsync_policy t07_lock t08_concurrent; do bash $t.sh || break; done
ROUNDS=30 bash t03_kill9.sh          # about 7 seconds per round
bash t09_perf.sh                     # about 4 minutes
```

`PORT` (default 18080) can be changed if it is taken; T07 uses `PORT+1`.

**`lib.sh`**

```bash
# kvtests/lib.sh: shared helpers. Source it from every test. Requires bash, curl, awk, od, dd, gzip.
set -u
KVD=${KVD:?set KVD to your kvd executable (absolute path)}
PORT=${PORT:-18080}; URL=http://127.0.0.1:$PORT
SCALE=${SCALE:-1}
T=$(mktemp -d /tmp/kvtest.XXXXXX); DIR=$T/data; mkdir -p "$DIR"
PID=""
fail()  { echo "FAIL $(basename "$0"): $*"; [ -n "$PID" ] && kill -9 "$PID" 2>/dev/null; echo "(work dir kept: $T)"; exit 1; }
pass()  { echo "PASS $(basename "$0")"; rm -rf "$T"; exit 0; }
# start [serve flags...]: launch the server on $DIR, wait until /admin/stats answers
start() {
  "$KVD" serve --dir "$DIR" --port "$PORT" "$@" 2>>"$T/server.log" &
  PID=$!
  local n=0
  until curl -sf "$URL/admin/stats" >/dev/null 2>&1; do
    n=$((n + 1)); [ $n -gt 200 ] && fail "server not ready after 20 s (see $T/server.log)"
    kill -0 "$PID" 2>/dev/null || fail "server exited during startup (see $T/server.log)"
    sleep 0.1
  done
}
stop()  { kill -TERM "$PID" 2>/dev/null; wait "$PID" 2>/dev/null; PID=""; }
crash() { kill -9 "$PID" 2>/dev/null; wait "$PID" 2>/dev/null; PID=""; }
code()  { curl -s -o /dev/null -w '%{http_code}' "$@"; }
put()   { code -X PUT --data-binary "$2" "$URL/kv/$1"; }          # put KEY VALUE -> status
del()   { code -X DELETE "$URL/kv/$1"; }
val()   { local c; c=$(code "$URL/kv/$1"); if [ "$c" = 200 ]; then curl -s "$URL/kv/$1"; else echo ABSENT; fi; }
stat_() { curl -s "$URL/admin/stats" | sed -n "s/.*\"$1\" *: *\([0-9]*\).*/\1/p"; }   # stat_ wal_bytes
size()  { wc -c < "$DIR/wal.log" | tr -d ' '; }
trunc_to() { dd if=/dev/null of="$1" bs=1 seek="$2" 2>/dev/null; }                      # truncate FILE BYTES
u32()   { od -An -tu4 -j"$2" -N4 "$1" | tr -d ' '; }                                   # u32 FILE OFFSET (little-endian host)
u8()    { od -An -tu1 -j"$2" -N1 "$1" | tr -d ' '; }
crc32_of_range() {                                                                      # FILE OFFSET LENGTH -> decimal CRC-32 (IEEE)
  dd if="$1" bs=1 skip="$2" count="$3" 2>/dev/null | gzip -c | tail -c 8 | head -c 4 | od -An -tu4 | tr -d ' '; }
sorted_dump_sum() { "$KVD" dump --dir "$DIR" | LC_ALL=C sort | cksum | cut -d' ' -f1,2; }
```

**`t01_api.sh`**: KR1, KR2, KR15.

```bash
#!/usr/bin/env bash
# KV1-KV5: the HTTP contract, no crashes involved.
. "$(dirname "$0")/lib.sh"
start --fsync always
[ "$(put a 1)" = 204 ]                         || fail "PUT a -> 204"
[ "$(val a)" = 1 ]                             || fail "GET a -> 1"
[ "$(put a 22)" = 204 ] && [ "$(val a)" = 22 ] || fail "overwrite"
[ "$(put empty '')" = 204 ] && [ "$(code $URL/kv/empty)" = 200 ] || fail "empty value is a value, not a delete"
[ "$(del a)" = 204 ] && [ "$(code $URL/kv/a)" = 404 ]             || fail "DELETE then GET -> 404"
[ "$(del never-existed)" = 204 ]               || fail "DELETE of a missing key is 204"
[ "$(code $URL/kv/a%20b)" = 400 ]              || fail "key with a space -> 400"
[ "$(code -X PUT --data x "$URL/kv/$(head -c 257 /dev/zero | tr '\0' k)")" = 400 ] || fail "257-byte key -> 400"
[ "$(head -c 1048576 /dev/zero | code -X PUT --data-binary @- $URL/kv/big)" = 204 ] || fail "1 MiB value accepted"
[ "$(head -c 1048577 /dev/zero | code -X PUT --data-binary @- $URL/kv/toobig)" = 413 ] || fail "1 MiB + 1 -> 413"
[ "$(code $URL/kv/toobig)" = 404 ]             || fail "rejected PUT must not be stored"
[ "$(stat_ keys)" = 2 ]                        || fail "stats.keys should be 2 (empty, big), got $(stat_ keys)"
stop; pass
```

**`t02_format.sh`**: KR3 to KR5, KR13, KR14 (byte-exact format).

```bash
#!/usr/bin/env bash
# KV6, KV7, KV8, KV17: byte-exact file format, group of 1000 operations, clean restart.
. "$(dirname "$0")/lib.sh"
start --fsync always
put a 1 >/dev/null
stop
[ "$(head -c 8 "$DIR/wal.log")" = "KVWAL001" ]  || fail "magic is not KVWAL001"
[ "$(size)" = 43 ]                              || fail "one PUT a=1 must give 16 + 8 + 17 + 1 + 1 = 43 bytes, got $(size)"
[ "$(u32 "$DIR/wal.log" 16)" = 19 ]             || fail "len field must be 19"
[ "$(u32 "$DIR/wal.log" 20)" = "$(crc32_of_range "$DIR/wal.log" 24 19)" ] || fail "crc32 (IEEE) over bytes 24..42 mismatch"
[ "$(u8 "$DIR/wal.log" 32)" = 1 ]               || fail "op byte of PUT must be 1"
[ "$(u32 "$DIR/wal.log" 33)" = 1 ] && [ "$(u32 "$DIR/wal.log" 37)" = 1 ] || fail "klen and vlen must be 1"
[ "$(tail -c 2 "$DIR/wal.log")" = "a1" ]        || fail "key then value must end the record"
rm -rf "$DIR"; mkdir -p "$DIR"
start --fsync always
for i in $(seq 1 1000); do [ "$(put "k$i" "v$i")" = 204 ] || fail "put $i"; done
for i in $(seq 10 10 1000); do [ "$(del "k$i")" = 204 ] || fail "del $i"; done
stop
out=$("$KVD" verify --dir "$DIR") || fail "verify exit status: $out"
[ "$out" = "OK records=1100 last_seq=1100 torn_tail_bytes=0" ] || fail "verify said: $out"
seq 1 1000 | awk '$1 % 10 != 0 { print "k" $1 "\tv" $1 }' | LC_ALL=C sort | cksum | cut -d' ' -f1,2 > "$T/expected.sum"
[ "$(sorted_dump_sum)" = "$(cat "$T/expected.sum")" ] || fail "dump checksum differs from the model"
start --fsync always
[ "$(val k1)" = v1 ] && [ "$(val k10)" = ABSENT ] && [ "$(val k999)" = v999 ] || fail "state after restart"
[ "$(stat_ keys)" = 900 ] || fail "keys after restart: $(stat_ keys)"
grep -q '^recovered records=1100 truncated_bytes=0 last_seq=1100' "$T/server.log" || fail "startup line missing or wrong: $(cat "$T/server.log")"
put new 1 >/dev/null; [ "$(stat_ last_seq)" = 1101 ] || fail "sequence numbers must continue after restart"
stop; pass
```

**`model.awk`** (the crash-consistency oracle used by T03). It reads the log of acknowledged operation indexes first and the log of attempted operations second. For every key it prints the state after the last acknowledged operation, plus any later unacknowledged attempts as alternatives: the in-flight operation at the moment of the kill may or may not have reached the log.

```awk
# usage: awk -f model.awk acks.log attempts.log
# attempts.log: "<idx> <P|D> <key>"; acks.log: "<idx>". Prints "<key> <state> [<alt state> ...]" where state is
# v<idx> or ABSENT: the state after the last ACKED op on the key, plus the states of any UNACKED later attempts.
FNR == NR { acked[$1] = 1; next }
{ idx = $1; k = $3; st = ($2 == "P") ? "v" idx : "ABSENT"; seen[k] = 1
  if (acked[idx]) { last[k] = idx; state[k] = st } else { nu++; ui[nu] = idx; uk[nu] = k; us[nu] = st } }
END { for (j = 1; j <= nu; j++) if (ui[j] > last[uk[j]]) alt[uk[j]] = alt[uk[j]] " " us[j]
      for (k in seen) print k, ((k in state) ? state[k] : "ABSENT") alt[k] }
```

**`t03_kill9.sh`**: KR6, KR10. A sequential writer logs each attempt before sending and each acknowledgement after the 204; the harness kills the server at a random moment (0.2 to 0.9 s), restarts it, and checks every key against the model before the next round, rotating through `always`, `interval:20` and `never`.

```bash
#!/usr/bin/env bash
# KV9, KV10: kill -9 at random moments under the three fsync policies. ROUNDS=30 by default.
. "$(dirname "$0")/lib.sh"
ROUNDS=${ROUNDS:-30}; MODEL="$(dirname "$0")/model.awk"
: > "$T/attempts.log"; : > "$T/acks.log"
writer() {   # sequential writer; exits at the first non-204 (the server died). Logs the attempt BEFORE sending, the ack AFTER 204.
  local i=$1 k c
  while :; do
    i=$((i + 1)); k=k$((RANDOM % 200))
    if [ $((RANDOM % 100)) -lt 15 ]; then echo "$i D $k" >> "$T/attempts.log"; c=$(code -X DELETE "$URL/kv/$k")
    else echo "$i P $k" >> "$T/attempts.log"; c=$(code -X PUT --data-binary "v$i" "$URL/kv/$k"); fi
    [ "$c" = 204 ] || return 0
    echo "$i" >> "$T/acks.log"
  done
}
check_model() {
  awk -f "$MODEL" "$T/acks.log" "$T/attempts.log" | while read -r k s alts; do
    a=$(val "$k")
    [ "$a" = "$s" ] && continue
    case " $alts " in *" $a "*) continue ;; esac
    echo "key $k: server has '$a', model allows '$s' $alts"; exit 1
  done
}
policies=(always interval:20 never)
for r in $(seq 1 "$ROUNDS"); do
  pol=${policies[$((r % 3))]}
  start --fsync "$pol"
  grep -q '^recovered ' "$T/server.log" || fail "round $r: no 'recovered' line"
  check_model || fail "round $r ($pol): acknowledged state lost or invented after kill -9 (see message above)"
  last=$(tail -n 1 "$T/attempts.log" 2>/dev/null | cut -d' ' -f1); writer "${last:-0}" &
  W=$!
  sleep "0.$((RANDOM % 8 + 2))"
  crash; wait "$W" 2>/dev/null
done
start --fsync always; check_model || fail "final check"; stop
"$KVD" verify --dir "$DIR" | grep -q '^OK ' || fail "final verify: $("$KVD" verify --dir "$DIR")"
echo "rounds=$ROUNDS acked_ops=$(wc -l < "$T/acks.log" | tr -d ' ')"
pass
```

**`t04_torn_tail.sh`**: KR8, KR13.

```bash
#!/usr/bin/env bash
# KV11: cut the last record at every interesting length; recovery must drop exactly that record.
. "$(dirname "$0")/lib.sh"
start --fsync always
for i in $(seq 1 50); do put "k$i" "value-$i" >/dev/null; done
S0=$(size); put k51 value-51 >/dev/null; S1=$(size); stop
REC=$((S1 - S0)); [ $REC -gt 8 ] || fail "last record is only $REC bytes?"
cp "$DIR/wal.log" "$T/full.log"
for cut in 1 2 4 7 8 9 $((REC / 2)) $((REC - 1)); do
  [ "$cut" -lt "$REC" ] || continue
  DIR="$T/cut$cut"; rm -rf "$DIR"; mkdir -p "$DIR"; cp "$T/full.log" "$DIR/wal.log"
  trunc_to "$DIR/wal.log" $((S1 - cut))
  out=$("$KVD" verify --dir "$DIR") || fail "cut=$cut: verify must treat a torn tail as OK, got: $out"
  [ "$out" = "OK records=50 last_seq=50 torn_tail_bytes=$((REC - cut))" ] || fail "cut=$cut: verify said '$out'"
  start --fsync always
  grep -q "^recovered records=50 truncated_bytes=$((REC - cut)) last_seq=50" "$T/server.log" || fail "cut=$cut: startup line: $(tail -n 2 "$T/server.log")"
  [ "$(val k50)" = value-50 ] && [ "$(val k51)" = ABSENT ] || fail "cut=$cut: wrong state"
  [ "$(size)" = "$S0" ] || fail "cut=$cut: recovery must truncate the file to $S0, it is $(size)"
  put k52 after-crash >/dev/null; crash
  start --fsync always; [ "$(val k52)" = after-crash ] || fail "cut=$cut: an append after recovery was lost (garbage left in front of it?)"
  [ "$(stat_ last_seq)" = 51 ] || fail "cut=$cut: seq after recovery should continue at 51"
  stop; echo "ok cut=$cut"
done
pass
```

**`t05_corruption.sh`**: KR9, KR13.

```bash
#!/usr/bin/env bash
# KV12: a flipped byte in the MIDDLE of the log is corruption (refuse to start); in the LAST record it is a torn tail.
. "$(dirname "$0")/lib.sh"
start --fsync always
for i in $(seq 101 200); do put "k$i" "val${i}" >/dev/null; done   # key 4 bytes, value 6 bytes -> 35-byte records
stop
[ "$(size)" = $((16 + 100 * 35)) ] || fail "expected 3516 bytes, got $(size)"
cp "$DIR/wal.log" "$T/pristine.log"
flip() { printf '\377' | dd of="$DIR/wal.log" bs=1 seek="$1" conv=notrunc 2>/dev/null; }
flip $((16 + 35 * 9 + 8 + 17 + 4 + 2))              # a value byte in record 10 (starts at offset 331)
out=$("$KVD" verify --dir "$DIR"); rc=$?
[ $rc = 1 ] && echo "$out" | grep -q '^BAD offset=331 ' || fail "verify: want exit 1 and 'BAD offset=331 ...', got rc=$rc '$out'"
before=$(cksum < "$DIR/wal.log")
"$KVD" serve --dir "$DIR" --port "$PORT" 2>"$T/server.log" & PID=$!; wait $PID; rc=$?; PID=""
[ $rc = 3 ] || fail "serve on a mid-log corruption must exit 3, got $rc"
[ "$(cksum < "$DIR/wal.log")" = "$before" ] || fail "a refused start must not modify the log"
grep -q 331 "$T/server.log" || fail "the error message should name offset 331"
cp "$T/pristine.log" "$DIR/wal.log"
flip $((16 + 35 * 99 + 8 + 17 + 4 + 2))              # a value byte in the LAST record (starts at offset 3481)
start --fsync always
grep -q '^recovered records=99 truncated_bytes=35 last_seq=99' "$T/server.log" || fail "tail corruption: $(tail -n 2 "$T/server.log")"
[ "$(val k199)" = val199 ] && [ "$(val k200)" = ABSENT ] || fail "tail corruption: wrong state"
stop; pass
```

**`t06_fsync_policy.sh`**: KR7 and the power-loss emulation of 12.3.

```bash
#!/usr/bin/env bash
# KV7, KV8: what each policy promises, observed through /admin/stats, then a power-loss emulation.
. "$(dirname "$0")/lib.sh"
mkkeys() { for i in $(seq 1 20); do put "k$i" "v$i" >/dev/null; done; }
fresh() { rm -rf "$DIR"; mkdir -p "$DIR"; }
# always: durable before the ack
start --fsync always; mkkeys
[ "$(stat_ synced_offset)" = "$(stat_ wal_bytes)" ] || fail "always: synced_offset must equal wal_bytes after every ack"
SO=$(stat_ synced_offset); crash
trunc_to "$DIR/wal.log" "$SO"   # power loss right after the last fsync loses nothing
start --fsync always; [ "$(val k20)" = v20 ] || fail "always: k20 lost"; stop
# never: acked but not synced; only the 16-byte header is ever synced
fresh; start --fsync never; mkkeys
[ "$(stat_ synced_offset)" = 16 ] && [ "$(stat_ wal_bytes)" -gt 16 ] || fail "never: synced_offset should stay 16, got $(stat_ synced_offset)"
SO=$(stat_ synced_offset); crash
trunc_to "$DIR/wal.log" "$SO"     # emulated power loss: everything after the last fsync disappears
start --fsync never; [ "$(val k1)" = ABSENT ] && [ "$(stat_ keys)" = 0 ] || fail "never: emulated power loss should empty the store"; stop
# interval: bounded loss window
fresh; start --fsync interval:100; mkkeys
sleep 0.5
[ "$(stat_ synced_offset)" = "$(stat_ wal_bytes)" ] || fail "interval:100: the background sync did not catch up within 400 ms"
put late 1 >/dev/null; SO=$(stat_ synced_offset); WB=$(stat_ wal_bytes)
[ "$WB" -ge "$SO" ] || fail "synced_offset can never exceed wal_bytes"
crash; trunc_to "$DIR/wal.log" "$SO"
start --fsync always; [ "$(val k20)" = v20 ] || fail "interval: data older than the interval must survive"; stop
pass
```

**`t07_lock.sh`**: KR11.

```bash
#!/usr/bin/env bash
# KV14: one server per data directory.
. "$(dirname "$0")/lib.sh"
start --fsync always; put a 1 >/dev/null
"$KVD" serve --dir "$DIR" --port $((PORT + 1)) 2>"$T/second.log" & S=$!
for _ in $(seq 1 50); do kill -0 $S 2>/dev/null || break; sleep 0.1; done
if kill -0 $S 2>/dev/null; then kill -9 $S; fail "second server on the same directory is still running"; fi
wait $S; rc=$?; [ $rc = 4 ] || fail "second server must exit 4, got $rc"
[ "$(val a)" = 1 ] || fail "first server damaged"
crash
start --fsync always; [ "$(val a)" = 1 ] || fail "lock must be released by kill -9 (use flock, not 'file exists')"
stop; pass
```

**`t08_concurrent.sh`**: KR12.

```bash
#!/usr/bin/env bash
# KV15: 16 concurrent clients, then kill -9; every acknowledged write must be there.
. "$(dirname "$0")/lib.sh"
start --fsync always
pids=""
for c in $(seq 1 16); do
  ( for i in $(seq 1 100); do
      [ "$(put "c${c}-k$i" "c${c}-v$i")" = 204 ] && echo "c${c}-k$i" >> "$T/acked.$c"; done ) &
  pids="$pids $!"
done
wait $pids
[ "$(cat "$T"/acked.* | wc -l | tr -d ' ')" = 1600 ] || fail "not all 1600 writes were acknowledged"
[ "$(stat_ last_seq)" = 1600 ] || fail "last_seq should be 1600, got $(stat_ last_seq)"
crash
start --fsync always
missing=0
for c in $(seq 1 16); do for i in 1 50 100; do [ "$(val "c${c}-k$i")" = "c${c}-v$i" ] || missing=$((missing + 1)); done; done
[ $missing = 0 ] || fail "$missing sampled keys missing after kill -9"
[ "$(stat_ keys)" = 1600 ] || fail "keys=$(stat_ keys), want 1600"
"$KVD" verify --dir "$DIR" | grep -q '^OK records=1600 ' || fail "verify"
stop; pass
```

**`t09_perf.sh`**: KN1 to KN4. It uses `sdm load http` (open loop, latency from the intended send time) as specified in `tools/CONTRACT.md`.

```bash
#!/usr/bin/env bash
# NFR1-NFR3 (SLOs). Needs the sdm binary ($SDM). Budgets are for the reference machine; SCALE multiplies them.
. "$(dirname "$0")/lib.sh"
SDM=${SDM:?set SDM to tools/target/release/sdm}
seq 1 100000 | awk '{ printf "/kv/key%06d\n", $1 }' > "$T/paths.txt"
head -c 64 /dev/zero | tr '\0' 'x' > "$T/body.txt"
p99() { sed -n 's/.*"p99": *\([0-9.]*\).*/\1/p' "$1" | head -1; }
lt()  { awk -v a="${1:-999999}" -v b="$2" -v s="$SCALE" 'BEGIN { exit !(a < b * s) }'; }
load() { "$SDM" load http --url "$URL" "$@" --report json >/dev/null; }
# PUT, fsync interval: 2000 rps
start --fsync interval:50
load --method PUT --path-file "$T/paths.txt" --body-file "$T/body.txt" --rps 2000 --duration 20s --warmup 3s --out "$T/put-interval.json"
lt "$(p99 "$T/put-interval.json")" 5 || fail "PUT interval p99 $(p99 "$T/put-interval.json") ms, budget 5 ms"
# GET: 5000 rps over 100k keys (the PUT run above filled most of them)
load --path-file "$T/paths.txt" --rps 5000 --duration 20s --warmup 3s --out "$T/get.json"
lt "$(p99 "$T/get.json")" 5 || fail "GET p99 $(p99 "$T/get.json") ms, budget 5 ms"
crash
# PUT, fsync always: 200 rps
rm -rf "$DIR"; mkdir -p "$DIR"; start --fsync always
load --method PUT --path-file "$T/paths.txt" --body-file "$T/body.txt" --rps 200 --duration 20s --warmup 3s --out "$T/put-always.json"
lt "$(p99 "$T/put-always.json")" 25 || fail "PUT always p99 $(p99 "$T/put-always.json") ms, budget 25 ms"
crash
# recovery time for about 1,000,000 records
rm -rf "$DIR"; mkdir -p "$DIR"; start --fsync never
load --method PUT --path-file "$T/paths.txt" --body-file "$T/body.txt" --rps 20000 --duration 50s --concurrency 64 --out "$T/fill.json"
echo "records written: $(stat_ last_seq), wal MiB: $(( $(stat_ wal_bytes) / 1048576 ))"
[ "$(stat_ last_seq)" -ge 900000 ] || echo "note: only $(stat_ last_seq) records; the load generator could not reach 20,000 rps"
crash; start --fsync always
ms=$(stat_ recovery_ms); echo "recovery_ms=$ms"
lt "$ms" 10000 || fail "recovery took $ms ms, budget 10000 ms (for about 1M records)"
stop; pass
```

## 15. Part B stretch goals

* **S1: group commit.** Under `always`, let concurrent writers share one `fsync`: each appends under the lock, then waits for a flush that covers its offset. Measure acknowledged writes per second at 1, 4, 16 and 64 clients, before and after, against the single-flush ceiling from your estimation (1 / fsync latency). Expect several times more throughput at 16 clients; report your number.
* **S2: snapshot and compaction.** `POST /admin/snapshot` writes `snapshot-<seq>.kvs` (sorted `key,value` records with a trailing checksum) to a temporary name, `fsync`s it, renames it, `fsync`s the directory, then starts a new log whose first record has `seq` greater than the snapshot's, and deletes the old log. Recovery loads the newest valid snapshot and replays the log after it. Add `KVD_CRASH_AT` hooks (`before_snapshot_fsync`, `after_snapshot_rename`, `after_new_wal_created`, `after_old_wal_deleted`) that abort the process at each point, and a test per hook. Every point must recover to the same state. `verify` must cover snapshots (extend KR13 for them).
* **S3: log segments** of 64 MiB with a manifest-free naming scheme (`wal-%020d.log`), recovery across segments, and deletion of segments covered by a snapshot.
* **S4: an LSM engine behind the same API** (README 6 and 17.4): memtable, sorted immutable runs, tombstones, a Bloom filter per run, size-tiered or leveled compaction. Measure write, read and space amplification on a 1 GB load with `iostat` or by counting bytes written, and compare with the formulas of README 6.2.
* **S5: checksummed everything.** A per-file checksum footer on snapshots, a header CRC on `wal.log`, and `verify --deep` that cross-checks snapshot and log.
* **S6: real power-loss testing** on a Linux VM with `dmsetup` `dm-flakey` or `dm-log-writes` (or an `LD_PRELOAD` shim that drops unsynced `write`s), replacing the truncation model of T06. Report what real devices do that the model did not.
* **S7: a read path that does not block on `fsync`.** Readers use a snapshot of the map (copy-on-write or sharded locks); show the GET p99 during a 200 ms `fsync` stall that you inject with `sdm proxy`-style latency on the disk path or with `ionice`.

## 16. Deliverables

1. `clinic/` with `seed.sh`, `bench.sh`, `accept.sh` (as given, plus your changes to the workload scripts), `fixes/`, `evidence/`, `results/summary.txt`, `replay.md`.
2. `postmortem.md` (section 11).
3. The `kvd` source, a README with build and run instructions (one command each), and `kvtests/` as given plus any tests you added.
4. `design.md` following `templates/design-doc.md`, one document for both parts. Keep the template's section numbers and headings; the project-specific content is:

| Template heading | What it must contain here |
|---|---|
| 1. Summary | Both parts in six sentences: the ten defects grouped by mechanism, the KV store's durability promise per policy. |
| 2. Requirements | Copy CR1 to CR8, KR1 to KR16, CN1 to CN3 and KN1 to KN5 with measured results; non-goals. |
| 3. Estimation | The section 3 frame, with derivations and the measured comparison. |
| 4. API | The HTTP API, CLI, exit codes and the stats fields of Part B; for Part A, the workload scripts as the "API" the application uses and which of them you changed. |
| 5. Data model | Part A: the index inventory and the new settings per table. Part B: byte layout, record validity, recovery state machine as a Mermaid `stateDiagram`. |
| 6. Architecture | Part A: a diagram of where each defect lives (client, pooler, executor, planner, storage, locks). Part B: threads, the lock, the append path and the fsync path (Mermaid `sequenceDiagram` for a PUT under `always` and under `interval`). |
| 7. Trade-offs considered | At least six decisions across both parts, each with options, a measured number, the cost of the winner and a revisit trigger. Suggested: C02 drop versus keep the wrong-order index; C03 range rewrite versus expression index; C07 `VACUUM FULL` window versus `pg_repack`-style alternatives; C09 `FOR UPDATE` versus SERIALIZABLE; classify holes as torn tail versus corruption; `always` versus `interval` default. |
| 8. Failure analysis | Table for Part B (crash at each point of the append path; disk full; fsync error; corrupt file; two servers; slow disk) with the "Tested?" column pointing to a test id; for Part A, what each defect would look like in production monitoring. |
| 9. Capacity plan | Part A: growth of `orders` and indexes at the stated insert rate and when each budget breaks. Part B: log size growth, recovery time versus log length, when you would need S2. |
| 10. Rollout | How you would apply each clinic fix to a live 20 M-row database (lock levels, `CONCURRENTLY`, ordering, rollback). |
| 11. Open questions | What you did not verify. |
| Appendix A | All measurement commands, seeds, `SCALE`, machine, Postgres and OS versions. |

## 17. Grading rubric

100 points. Each criterion is scored at one of four levels; the points are the level's fraction of the weight (Exemplary 100 percent, Proficient 75, Developing 40, Insufficient 0).

| Criterion (weight) | Exemplary | Proficient | Developing | Insufficient |
|---|---|---|---|---|
| Diagnosis quality (15) | All ten diagnoses name the mechanism with the confirming evidence, written before the fix; at least three wrong first hypotheses are documented honestly | Mechanisms right for eight or nine; evidence present, hypotheses written afterwards | Symptoms restated ("seq scan, add index") without mechanism for several cases | Guessing; fixes without diagnosis |
| Fix quality and write-side cost (15) | Minimal fixes; every index sized and its tps cost measured; net index count at most plus 2; `CONCURRENTLY` and lock levels considered; fixes replay on a fresh seed | Budgets met; costs reported for most fixes; replay works | Budgets met by brute force (extra indexes everywhere, planner switches) | Budgets missed or `ins` below 80 percent |
| Evidence and measurement (10) | Before and after plans and snapshots for all cases; open-loop numbers with schedule lag; floor and RTT calibrated; reproducible with seeds and `SCALE` justified | Evidence for all cases, minor gaps in calibration | Closed-loop or single-run numbers; plans without buffers | Numbers without plans or snapshots |
| Postmortem and prevention (10) | Honest "did not work" entries; alerts or guards that would have caught each defect; cross-cutting interactions between fixes identified | Complete template, generic guards | Template filled with one-liners | Missing |
| KV format and recovery (15) | Byte-exact format; CRC verified against an independent implementation; torn tail versus corruption handled per 12.4, including the hole limitation discussed; T04 and T05 pass | T04 and T05 pass; limitation not discussed | Torn tail handled but mid-log corruption silently dropped data, or the reverse | Replays without checksums |
| Crash harness and oracle (10) | T03 passes 200 rounds; deliberately broken variant caught and documented; the oracle's in-flight-operation reasoning explained correctly in your own words | 30 rounds pass; broken variant caught | Passes but never shown to fail | No kill -9 testing |
| Durability reasoning (8) | Clear on what `kill -9` versus power loss test; T06 passes; `synced_offset` invariant holds; per-policy promises stated precisely including directory fsync | Policies correct, directory fsync missed | Treats `interval` and `always` as equivalent under `kill -9` | `fsync` after the ack, or never |
| Performance and SLOs (5) | KN1 to KN4 met with a per-policy table; group commit (S1) or an explained bound | Targets met without analysis | Targets missed with an explanation | Not measured |
| Design document (12) | Template headings complete; at least six real trade-offs; failure tables with honest "Tested?" columns; derivations in estimation; Mermaid diagrams render | Complete with generic trade-offs | Several sections thin | Template not followed |

Interpretation: 90 to 100 means you could run this clinic as an on-call and defend the store in a design review; 75 to 89 is solid with gaps to fix; 50 to 74 means redo the weakest criteria; below 50 repeat Labs 3, 5, 6, 8 and 9 first.

## 18. Verification status (author's notes)

Verified by running, on a 200,000-order dataset in a throwaway `postgres:16` container (pure-SQL fallback loader, 20k users, 10k products, 20k orders with items, `HOLD=5000`, `SESSIONS=30000`): `seed.sh` end to end, `bench.sh` for every case, and the fixes for C02 (index swap), C06 (lock timeout with retry: p99 104 ms, max 174 ms, migration completed), C07 (drop index, autovacuum and fillfactor settings, `VACUUM FULL`: size ratio 13.1 to 1.46, update p99 564 ms to 1.9 ms), C08 (`ANALYZE`: 2.5 ms to 0.1 ms, plan flips back to a backward index scan), C09 (parent-row `FOR UPDATE`, and SERIALIZABLE with `--max-tries=50`: violations 5 to 0), C10 (PgBouncer in transaction mode, pool 30: peak server connections 167 to 30, p99 7,500 ms to 110 ms) and the baselines of C01 to C05. The Part B scripts were verified against a throwaway Python reference implementation (T01 to T08; T03 was also run against a deliberately broken variant and failed as intended).

Not verified: any number at 20 M rows (all budgets are expectations and the full-scale baselines of C01, C03, C05 and C08 especially); fixes for C01, C03, C04 and C05 (standard, not run); `sdm gen` loading (the toolbox's `gen` subcommands print `not implemented` at the time of writing; the fallback path was used); `sdm load http` and `sdm proxy` (T09 and the C04 proxy run); the Linux `host.docker.internal` workaround; T09 entirely (no reference implementation was benchmarked); T03 with `ROUNDS=200`.

## Appendix A: running PgBouncer next to the clinic stack

```sh
docker build -t sdm-pgbouncer infra/pgbouncer
docker run -d --name clinic-pgb --network sdm-postgres_default \
  -e DB_HOST=postgres -e DB_NAME=app -e DB_USER=app -e DB_PASSWORD=app \
  -e POOL_MODE=transaction -e DEFAULT_POOL_SIZE=30 sdm-pgbouncer
PGB_HOST=clinic-pgb PGB_PORT=6432 sh clinic/bench.sh c10 pooled
docker rm -f clinic-pgb          # when done
```

The network name is Compose's default `<project>_default` for `infra/compose/postgres.yml` (project `sdm-postgres`). `bench.sh` keeps sampling server connections on the direct socket, so the peak you see is the real server-side count. `SHOW POOLS` is available from `psql -h clinic-pgb -p 6432 -U app pgbouncer` (the `app` user is the admin user of this image).
