# Module 03 labs: Data modeling and database design

Ten labs on PostgreSQL 16. Labs 1-8 follow the numbering used in the lesson (`README.md`, section 16); labs 9 (ledger) and 10 (star schema) complete the module. Do lab 1 first: labs 2, 5, 9 and 10 reuse its tables. Labs 3, 4, 6, 7 and 8 are self-contained after the common setup.

Every lab states a **falsifiable expectation** and a **Break it** step. Numbers marked "hardware-dependent" move with your CPU, disk, Docker VM size and background load. Your job is to check the shape and the ratios, then record the exact values you got. Keep a lab notebook: date, git SHA, commands, seeds, raw numbers, verdict.

Language policy: everything here is SQL, `psql`, `pgbench`, shell and `sdm`. Use any language for the optional stretch items.

Volumes. Each lab has a **quick path** (finishes in minutes, fits in about 2 GB of disk and the default Docker VM) and a **full path** (20M+ orders or the equivalent; 30 to 90 minutes of waiting, about 15 GB of disk, Docker VM with 6 GB RAM). The effects of cache pressure (labs 3, 5) only appear on the full path, because the quick path fits in `shared_buffers` plus the OS page cache. Say which path you ran in your notebook.

---

## 0. Common setup (do once)

```sh
# From the repo root.
docker compose -f infra/compose/postgres.yml up -d --wait     # PostgreSQL 16 on localhost:5432, user/db/password: app

# Helpers: psql and pgbench run inside the container, so the host needs only Docker.
pg()   { docker compose -f infra/compose/postgres.yml exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 "$@"; }
pgi()  { docker compose -f infra/compose/postgres.yml exec postgres psql -U app -d app; }     # interactive: paste SQL blocks here
pgb()  { docker compose -f infra/compose/postgres.yml exec -T postgres pgbench -U app "$@" app; }      # database name goes last
pgfile() { docker compose -f infra/compose/postgres.yml exec -T postgres sh -c "cat > /tmp/$1"; }   # usage: pgfile x.sql <<'EOF' ... EOF

# Optional: the toolbox. Without it, every lab has a pure-SQL fallback; use whichever you have.
(cd tools && cargo build --release) && export PATH="$PWD/tools/target/release:$PATH"
sdm gen --help | head -3
```

Conventions used below:

* SQL blocks that start a lab are meant to be pasted into `pgi` (a persistent psql session, so `\set` variables and `search_path` stick). Blocks labelled `session A` / `session B` are for two terminals, each running `pgi`.
* `\timing on` is assumed wherever a time is requested. `EXPLAIN (ANALYZE, BUFFERS)` output: read `Execution Time`, `Buffers: shared hit/read`, and estimated versus actual `rows`.
* Compose is configured with `shared_buffers=256MB`, `track_io_timing=on`, `max_connections=200`. A machine with 8 cores and an SSD is the reference; scale expectations if yours differs. `fsync` is on, so commit-bound workloads are limited by your disk's flush latency (hardware-dependent, 0.2 ms on a good NVMe, 2 to 8 ms through some Docker Desktop file systems).
* Every `sdm gen` call passes an explicit `--seed`. The pure-SQL fallbacks call `setseed(0.42)`; they are reproducible on the same Postgres version and plan, not byte-identical to `sdm`.

### 0.1 The base dataset: schema `shop` (this is Lab 1's job)

Variables for the two paths. Paste one pair into `pgi` before running anything in Lab 1:

```sql
-- quick path
\set n_users 100000
\set n_products 10000
\set n_orders 1000000
-- full path (instead):  \set n_users 2000000  \set n_products 100000  \set n_orders 20000000
```

---

## Lab 1: Build and load the marketplace base tables, then size everything

### Goal

Create the four base tables (`users`, `products`, `orders`, `order_items`), load them with deterministic data, and reconcile what the database reports (`pg_relation_size`) with the lesson's arithmetic (tuple header 24 B, line pointer 4 B, alignment padding, index entry sizes). Also verify the column-order claim of lesson section 6.3.

### Setup

```sql
CREATE SCHEMA shop;
SET search_path = shop, public;
CREATE TABLE users (
  id bigint PRIMARY KEY, username text NOT NULL, email text NOT NULL UNIQUE,
  country char(2) NOT NULL, plan text NOT NULL CHECK (plan IN ('free','pro','enterprise')),
  created_at timestamptz NOT NULL, last_login_at timestamptz, is_active boolean NOT NULL);
CREATE TABLE products (
  id bigint PRIMARY KEY, sku text NOT NULL UNIQUE, title text NOT NULL, category text NOT NULL,
  price_cents bigint NOT NULL CHECK (price_cents >= 0), currency char(3) NOT NULL,
  stock int NOT NULL, created_at timestamptz NOT NULL);
CREATE TABLE orders (
  id bigint PRIMARY KEY, user_id bigint NOT NULL,
  status text NOT NULL CHECK (status IN ('pending','paid','shipped','delivered','cancelled','refunded')),
  total_cents bigint NOT NULL, currency char(3) NOT NULL, created_at timestamptz NOT NULL);
CREATE TABLE order_items (
  order_id bigint NOT NULL, line_no int NOT NULL, product_id bigint NOT NULL,
  quantity int NOT NULL CHECK (quantity > 0), unit_price_cents bigint NOT NULL,
  PRIMARY KEY (order_id, line_no));
```

Load, option A: `sdm` (run in the host shell; the sizes follow the variables above, so adjust `--count` for the full path: users 2m, products 100k, orders 20m, items `--orders 20m`).

```sh
C='\copy %s FROM STDIN WITH (FORMAT csv)'
time sdm gen users       --count 100k --seed 42 --no-header                                                  | pg -c "$(printf "$C" shop.users)"
time sdm gen products    --count 10k  --seed 43 --categories 50 --no-header                                   | pg -c "$(printf "$C" shop.products)"
time sdm gen orders      --count 1m   --seed 44 --users 100k --user-skew zipf:1.1 --no-header                  | pg -c "$(printf "$C" shop.orders)"
time sdm gen order-items --orders 1m  --seed 45 --products 10k --items-per-order mean:3 --product-skew zipf:1.1 --no-header | pg -c "$(printf "$C" shop.order_items)"
```

Load, option B: pure-SQL fallback (no `sdm` needed). Skewed users and products (`random()^2`, `random()^3`), 1 to 5 items per order (mean 3), six years of timestamps.

```sql
SELECT setseed(0.42);
INSERT INTO users
SELECT g, 'user' || g, 'user' || g || '@example.com',
       (ARRAY['US','IN','BR','DE','GB','FR','JP','KR','CA','AU'])[1 + floor(10 * r.a ^ 2)::int],
       CASE WHEN r.b < 0.90 THEN 'free' WHEN r.b < 0.99 THEN 'pro' ELSE 'enterprise' END,
       timestamptz '2020-01-01' + r.c * interval '2191 days',
       timestamptz '2020-01-01' + (r.c + (1 - r.c) * r.d) * interval '2191 days',
       r.d < 0.9
FROM generate_series(1, :n_users) g, LATERAL (SELECT random() a, random() b, random() c, random() d WHERE g IS NOT NULL OFFSET 0) r;

INSERT INTO products
SELECT g, 'SKU-' || lpad(g::text, 8, '0'), 'Product ' || g, 'cat' || (1 + (g % 50)),
       (199 + floor(exp(r.a * 8)))::bigint, 'USD', floor(r.b * 1000)::int,
       timestamptz '2020-01-01' + r.b * interval '2191 days'
FROM generate_series(1, :n_products) g, LATERAL (SELECT random() a, random() b WHERE g IS NOT NULL OFFSET 0) r;

INSERT INTO orders
SELECT g, 1 + floor(:n_users * r.a ^ 2)::bigint,
       (ARRAY['pending','paid','shipped','delivered','cancelled','refunded'])[1 + CASE WHEN r.b < 0.05 THEN 0 WHEN r.b < 0.15 THEN 1 WHEN r.b < 0.25 THEN 2 WHEN r.b < 0.90 THEN 3 WHEN r.b < 0.95 THEN 4 ELSE 5 END],
       (500 + floor(r.c ^ 2 * 50000))::bigint, 'USD',
       timestamptz '2020-01-01' + r.d * interval '2191 days'
FROM generate_series(1, :n_orders) g, LATERAL (SELECT random() a, random() b, random() c, random() d WHERE g IS NOT NULL OFFSET 0) r;

INSERT INTO order_items
SELECT o.id, ln, 1 + floor(:n_products * random() ^ 3)::bigint, 1 + floor(random() * 3)::int, (200 + floor(random() * 20000))::bigint
FROM orders o, LATERAL generate_series(1, 1 + (o.id % 5)::int) ln;
```

### Tasks

1. Time the load (`\timing on` for option B, `time` for option A). Then record the row counts. Expect `order_items` to be about 3 x `orders`.
   ```sql
   ANALYZE;
   SELECT (SELECT count(*) FROM users) users, (SELECT count(*) FROM products) products, (SELECT count(*) FROM orders) orders, (SELECT count(*) FROM order_items) items;
   ```
2. Add the foreign keys, timing each. Add them `NOT VALID` first, then `VALIDATE CONSTRAINT` (the safe production pattern from lesson section 12.1), and compare against adding one directly:
   ```sql
   ALTER TABLE orders      ADD FOREIGN KEY (user_id)    REFERENCES users(id)    NOT VALID;
   ALTER TABLE order_items ADD FOREIGN KEY (order_id)   REFERENCES orders(id)   NOT VALID;
   ALTER TABLE order_items ADD FOREIGN KEY (product_id) REFERENCES products(id) NOT VALID;
   ALTER TABLE orders VALIDATE CONSTRAINT orders_user_id_fkey;
   ALTER TABLE order_items VALIDATE CONSTRAINT order_items_order_id_fkey;
   ALTER TABLE order_items VALIDATE CONSTRAINT order_items_product_id_fkey;
   ```
   If a validation fails, your generator produced an orphan: find it with a `LEFT JOIN ... WHERE parent.id IS NULL` and decide whether the data or the constraint is wrong.
3. Size report, one row per table:
   ```sql
   SELECT c.relname, c.reltuples::bigint AS rows,
          pg_size_pretty(pg_relation_size(c.oid)) AS heap,
          pg_size_pretty(pg_indexes_size(c.oid)) AS indexes,
          pg_size_pretty(pg_total_relation_size(c.oid)) AS total,
          round(pg_relation_size(c.oid)::numeric / NULLIF(c.reltuples::numeric, 0), 1) AS heap_bytes_per_row
   FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
   WHERE n.nspname = 'shop' AND c.relkind = 'r' ORDER BY pg_total_relation_size(c.oid) DESC;
   ```
4. Predict, then measure, the `orders` primary-key index size: entry = 8 B header + 8 B key + 4 B line pointer = 20 B; about 8,150 B usable per page at 90% fill gives 366 entries per page. Compute `pages = rows / 366` and compare with `pg_relation_size('shop.orders_pkey') / 8192`. Then read the measured density:
   ```sql
   CREATE EXTENSION IF NOT EXISTS pgstattuple SCHEMA public;
   SELECT index_size / 8192 AS pages, avg_leaf_density FROM pgstatindex('shop.orders_pkey');
   ```
5. Column-order experiment (lesson 6.3). Two tables with the same four columns in different order, 1M rows each:
   ```sql
   CREATE TABLE pad_bad  (a boolean NOT NULL, b bigint NOT NULL, c boolean NOT NULL, d bigint NOT NULL);
   CREATE TABLE pad_good (b bigint NOT NULL, d bigint NOT NULL, a boolean NOT NULL, c boolean NOT NULL);
   INSERT INTO pad_bad  SELECT true, g, false, g FROM generate_series(1, 1000000) g;
   INSERT INTO pad_good SELECT g, g, true, false FROM generate_series(1, 1000000) g;
   SELECT 'bad' t, pg_relation_size('pad_bad') b UNION ALL SELECT 'good', pg_relation_size('pad_good');
   ```
   Predict first: a 56 B tuple + 4 B pointer gives 136 tuples per 8,168 B page (7,353 pages, 60.2 MB); a 48 B tuple (42 rounded up to the 8 B alignment) + 4 B pointer gives 157 per page (6,369 pages, 52.2 MB).

### What to measure

Load seconds per table; rows/s; heap, index and total size per table; bytes per row; FK validation seconds; index density; bad versus good column-order size.

### Expected observations (hardware-dependent where noted)

* Quick path load: `sdm` pipe 10 to 40 s for the four tables together; SQL fallback 15 to 60 s (hardware-dependent).
* `orders` heap: 80 to 86 B per row including padding and the line pointer (a 72 B aligned tuple; text and `char(3)` are not fixed width), about 79 to 82 MB per million rows. `order_items`: 62 to 70 B per row. Total database after the quick path: 480 to 560 MB (measured 523 MB including the two `UNIQUE` indexes on `users`).
* `orders_pkey`: about 21 MB per million rows (2,745 pages measured against 2,732 predicted; `avg_leaf_density` 90). Your prediction in task 4 should land within 5%.
* Column order: `pad_bad` is 60.2 MB (7,353 pages), `pad_good` 52.2 MB (6,369 pages): a 13.4% saving, deterministic on any hardware.
* `NOT VALID` plus `VALIDATE` takes about as long in wall-clock as the direct form, but only the validation step is concurrent with writes; the lock-hold time of the first statement is milliseconds. That is the point, not speed.

### Break it

Delete a parent row that children reference, then price the missing FK index:
```sql
BEGIN; DELETE FROM orders WHERE id = 1; ROLLBACK;      -- ERROR: still referenced from order_items (the FK check works, and is fast: order_id leads the PK)
SELECT id AS lonely FROM users u WHERE NOT EXISTS (SELECT 1 FROM orders o WHERE o.user_id = u.id) LIMIT 1 \gset
BEGIN; EXPLAIN (ANALYZE) DELETE FROM users WHERE id = :lonely; ROLLBACK;   -- a user with no orders, so the delete succeeds; orders.user_id is NOT indexed yet
```
The plan's last lines show `Trigger for constraint orders_user_id_fkey: time=...`: the referential check scans all of `orders` for each deleted user (about 90 ms per million rows on a laptop-class machine; hardware-dependent). Now fix it and repeat:
```sql
CREATE INDEX ON orders (user_id, created_at DESC);
```
The trigger time falls to well under a millisecond. Postgres does not index referencing columns for you.

### Reflection

1. Which of the four tables is closest to the 24 + data + 4 formula, and where does your measured bytes-per-row deviate? (Hint: `text` and `char(n)` headers, alignment.)
2. You were told "UNIQUE on email is redundant because id is the PK." Using the size report, what does the redundant-looking index cost per million users, and what does removing it risk?
3. The FK on `order_items.product_id` cost 0 bytes of storage but something else. What?

### Cleanup

Keep `shop` for labs 2, 5, 9, 10. To reset everything: `docker compose -f infra/compose/postgres.yml down -v`.

---

## Lab 2: Normalized versus denormalized, measured

### Goal

Take three realistic read queries over the normalized `shop` schema and a denormalized alternative for each. Compare plans (`EXPLAIN (ANALYZE, BUFFERS)`), read buffers, and the write-side cost of keeping the copies consistent. Then reproduce the hot-counter limit from lesson section 5.3.

### Setup

```sql
SET search_path = shop, public;
\timing on
CREATE INDEX IF NOT EXISTS orders_user_created ON orders (user_id, created_at DESC);
CREATE INDEX IF NOT EXISTS orders_created ON orders (created_at);
CREATE INDEX IF NOT EXISTS items_product ON order_items (product_id);
ANALYZE;
SELECT max(created_at) AS tmax FROM orders \gset
\set uid 5000
```

The three queries (normalized form). Q1 is an order-history page, Q2 is revenue by category for the last 30 days of data, Q3 is the top 20 products by units in the same window.

```sql
-- Q1: last 20 orders of one user with line count and product titles
EXPLAIN (ANALYZE, BUFFERS)
WITH recent AS (
  SELECT id, status, total_cents, created_at FROM orders WHERE user_id = :uid ORDER BY created_at DESC LIMIT 20)
SELECT r.id, r.status, r.total_cents, r.created_at, count(*) AS lines, sum(i.quantity) AS units,
       string_agg(p.title, ', ' ORDER BY i.line_no) AS titles
FROM recent r JOIN order_items i ON i.order_id = r.id JOIN products p ON p.id = i.product_id
GROUP BY r.id, r.status, r.total_cents, r.created_at ORDER BY r.created_at DESC;

-- Q2: revenue by category, last 30 days of data
EXPLAIN (ANALYZE, BUFFERS)
SELECT p.category, sum(i.quantity * i.unit_price_cents) AS revenue_cents, sum(i.quantity) AS units
FROM orders o JOIN order_items i ON i.order_id = o.id JOIN products p ON p.id = i.product_id
WHERE o.created_at >= :'tmax'::timestamptz - interval '30 days' AND o.status NOT IN ('cancelled','refunded')
GROUP BY p.category ORDER BY revenue_cents DESC;

-- Q3: top 20 products by units, same window
EXPLAIN (ANALYZE, BUFFERS)
SELECT i.product_id, sum(i.quantity) AS units
FROM orders o JOIN order_items i ON i.order_id = o.id
WHERE o.created_at >= :'tmax'::timestamptz - interval '30 days' AND o.status NOT IN ('cancelled','refunded')
GROUP BY i.product_id ORDER BY units DESC LIMIT 20;
```

Denormalized structures (one per query):

```sql
-- D1: one wide row per order, line summaries embedded (a copied column "cache": titles are copies of products.title)
CREATE TABLE order_wide AS
SELECT o.id AS order_id, o.user_id, o.status, o.total_cents, o.created_at,
       count(*)::int AS lines, sum(i.quantity)::int AS units,
       jsonb_agg(jsonb_build_object('p', i.product_id, 't', p.title, 'q', i.quantity, 'u', i.unit_price_cents) ORDER BY i.line_no) AS items
FROM orders o JOIN order_items i ON i.order_id = o.id JOIN products p ON p.id = i.product_id
GROUP BY o.id;
ALTER TABLE order_wide ADD PRIMARY KEY (order_id);
CREATE INDEX ON order_wide (user_id, created_at DESC);

-- D2: summary table for Q2 (grain: day x category)
CREATE TABLE daily_category_revenue AS
SELECT o.created_at::date AS day, p.category, sum(i.quantity * i.unit_price_cents) AS revenue_cents, sum(i.quantity) AS units
FROM orders o JOIN order_items i ON i.order_id = o.id JOIN products p ON p.id = i.product_id
WHERE o.status NOT IN ('cancelled','refunded') GROUP BY 1, 2;
ALTER TABLE daily_category_revenue ADD PRIMARY KEY (day, category);

-- D3: summary table for Q3 (grain: day x product)
CREATE TABLE daily_product_units AS
SELECT o.created_at::date AS day, i.product_id, sum(i.quantity) AS units
FROM orders o JOIN order_items i ON i.order_id = o.id
WHERE o.status NOT IN ('cancelled','refunded') GROUP BY 1, 2;
ALTER TABLE daily_product_units ADD PRIMARY KEY (day, product_id);
ANALYZE;
```

Denormalized reads:

```sql
EXPLAIN (ANALYZE, BUFFERS) SELECT order_id, status, total_cents, created_at, lines, units,
  (SELECT string_agg(x->>'t', ', ') FROM jsonb_array_elements(items) x) AS titles
FROM order_wide WHERE user_id = :uid ORDER BY created_at DESC LIMIT 20;

EXPLAIN (ANALYZE, BUFFERS) SELECT category, sum(revenue_cents) AS revenue_cents, sum(units) AS units
FROM daily_category_revenue WHERE day >= (:'tmax'::timestamptz - interval '30 days')::date GROUP BY category ORDER BY 2 DESC;

EXPLAIN (ANALYZE, BUFFERS) SELECT product_id, sum(units) AS units
FROM daily_product_units WHERE day >= (:'tmax'::timestamptz - interval '30 days')::date GROUP BY product_id ORDER BY 2 DESC LIMIT 20;
```

(The boundary day is counted whole in the summary version; the totals differ slightly from Q2/Q3. Note the difference in your notebook: it is a real semantic cost of summaries.)

Write-side scripts for `pgbench` (host shell). The normalized insert writes 4 rows; the denormalized one also maintains `order_wide` and one summary upsert per line (zipfian products, so hot products collide):

```sh
pg -c "CREATE SEQUENCE IF NOT EXISTS shop.lab2_seq START 2000000000;"
pgfile w_norm.sql <<'EOF'
\set uid random(1, 100000)
\set p1 random_zipfian(1, 10000, 1.1)
\set p2 random_zipfian(1, 10000, 1.1)
\set p3 random_zipfian(1, 10000, 1.1)
SELECT nextval('shop.lab2_seq') AS oid \gset
BEGIN;
INSERT INTO shop.orders VALUES (:oid, :uid, 'pending', 3000, 'USD', now());
INSERT INTO shop.order_items VALUES (:oid, 1, :p1, 1, 1000), (:oid, 2, :p2, 1, 1000), (:oid, 3, :p3, 1, 1000);
END;
EOF
pgfile w_denorm.sql <<'EOF'
\set uid random(1, 100000)
\set p1 random_zipfian(1, 10000, 1.1)
\set p2 random_zipfian(1, 10000, 1.1)
\set p3 random_zipfian(1, 10000, 1.1)
SELECT nextval('shop.lab2_seq') AS oid \gset
BEGIN;
INSERT INTO shop.orders VALUES (:oid, :uid, 'pending', 3000, 'USD', now());
INSERT INTO shop.order_items VALUES (:oid, 1, :p1, 1, 1000), (:oid, 2, :p2, 1, 1000), (:oid, 3, :p3, 1, 1000);
INSERT INTO shop.order_wide SELECT :oid, :uid, 'pending', 3000, now(), 3, 3,
  (SELECT jsonb_agg(jsonb_build_object('p', p.id, 't', p.title, 'q', 1, 'u', 1000)) FROM shop.products p WHERE p.id IN (:p1, :p2, :p3));
INSERT INTO shop.daily_product_units VALUES (current_date, :p1, 1) ON CONFLICT (day, product_id) DO UPDATE SET units = daily_product_units.units + 1;
INSERT INTO shop.daily_product_units VALUES (current_date, :p2, 1) ON CONFLICT (day, product_id) DO UPDATE SET units = daily_product_units.units + 1;
INSERT INTO shop.daily_product_units VALUES (current_date, :p3, 1) ON CONFLICT (day, product_id) DO UPDATE SET units = daily_product_units.units + 1;
END;
EOF
```

(Three separate upserts, not one three-row statement: a single multi-row `ON CONFLICT DO UPDATE` fails with "command cannot affect row a second time" whenever two of the zipfian products coincide, which is frequent. In production you would aggregate the batch first. The `order_wide` insert uses `IN (...)`, so duplicate products collapse into one JSON line; fine for a benchmark.) Run both:

```sh
pgb -n -f /tmp/w_norm.sql   -c 8 -j 4 -T 30 -P 10
pgb -n -f /tmp/w_denorm.sql -c 8 -j 4 -T 30 -P 10
```

Look at `number of failed transactions` and `latency average` for the denormalized run. If you see failures, they are deadlocks (`docker compose -f infra/compose/postgres.yml logs postgres | grep -c 'deadlock detected'`): two transactions upserting the same hot products in opposite order. The standard fix is a global lock order. Add these lines after the four `\set` lines of `w_denorm.sql` and upsert `:lo`, `:mid`, `:hi` in that order (save as `w_denorm2.sql` and rerun):

```text
\set lo least(:p1, :p2, :p3)
\set hi greatest(:p1, :p2, :p3)
\set mid :p1 + :p2 + :p3 - :lo - :hi
```

Hot counter (lesson 5.3):

```sql
CREATE TABLE hot1 (id int PRIMARY KEY, n bigint NOT NULL);           INSERT INTO hot1 VALUES (1, 0);
CREATE TABLE hot16 (id int PRIMARY KEY, n bigint NOT NULL);          INSERT INTO hot16 SELECT g, 0 FROM generate_series(1, 16) g;
```
```sh
pgfile h1.sql  <<'EOF'
UPDATE shop.hot1 SET n = n + 1 WHERE id = 1;
EOF
pgfile h16.sql <<'EOF'
\set b random(1, 16)
UPDATE shop.hot16 SET n = n + 1 WHERE id = :b;
EOF
pgb -n -f /tmp/h1.sql  -c 16 -j 4 -T 20
pgb -n -f /tmp/h16.sql -c 16 -j 4 -T 20
```
(If `search_path` is not `shop` for pgbench sessions, schema-qualify the tables as above; in the blocks you pasted into `pgi` they were created in `shop`.)

### Tasks

1. Run each normalized query three times; record the median `Execution Time` and `Buffers: shared hit + read`. Record which join strategy and scan types the planner chose, and where estimated and actual rows diverge.
2. Run the three denormalized reads and record the same. Compute speed-up and buffer ratio.
3. Run the two write benchmarks. Record tps and average latency for each.
4. Run the hot-counter pair. Record tps and the `latency average`.
5. Compute the **break-even**: if the order-history page is read R times per order placed and the denormalized write costs W extra milliseconds, at what R does D1 win overall?

### What to measure

Execution ms and shared buffers per query pair; table sizes of `order_wide`, `daily_*` versus the base tables (`pg_total_relation_size`); write tps normalized versus denormalized; hot-counter tps one row versus 16 rows.

### Expected observations (ranges; hardware-dependent)

* Q1 normalized with the `(user_id, created_at DESC)` index: 3 to 12 ms (about 20 index entries, about 60 order lines, joins by nested loop with index lookups; the first run on cold cache can be 10 to 15 ms). D1: 0.2 to 1.5 ms. Speed-up 3x to 20x, 5x to 20x fewer buffers. The absolute numbers are small: indexing already made Q1 fine, so the honest conclusion is "D1 is not needed unless the page is extremely hot".
* Q2 normalized on the quick path (about 14k orders and 42k lines in the window): 150 to 450 ms (measured 180 to 250 ms warm; a parallel sequential scan of `order_items` joined to the window of orders); D2: 0.7 to 7 ms because it reads about 1,550 rows. Speed-up 40x to 400x. On the full path the normalized time grows about 20x and D2 does not.
* Q3 is the cautionary tale. Normalized: 80 to 250 ms. D3 (`daily_product_units`, grain day x product): 55 to 350 ms, **no win**, because at this volume each product sells a few times per day so the summary has 2.1M rows against 3M order lines (0.7x): it barely collapses anything. A summary only pays when its grain collapses many raw rows into one. Compute `count(*)` of the summary versus the raw rows before building one; coarsening the grain (product x month) fixes the ratio but breaks the "last 30 days" window.
* `order_wide` is smaller, not larger, than the pair it replaces here: 385 MB versus 488 MB for `orders` plus `order_items` (it drops the 3M-entry composite PK and the per-line tuple headers; it adds the title strings and JSON keys). Expect 0.6x to 1.2x; the title duplication grows with title length.
* Write benchmark, 8 clients (measured: normalized about 6,400 tps; denormalized with unsorted upserts 157 tps with 0.5% failed transactions; sorted upserts 2,700 tps): the unsorted denormalized run collapses by 10x to 50x because zipfian products make the summary rows hot, two transactions lock the same rows in opposite order and every deadlock costs `deadlock_timeout` (1 s) before Postgres breaks it. After lock ordering, expect 30% to 70% of the normalized tps (hardware-dependent). The lesson: denormalization moves cost into the write path and adds contention you did not have.
* Hot counter, 16 clients: `hot16` 3x to 8x the tps of `hot1` (measured 4,000 versus 25,600 tps). If your disk flushes very fast the gap shrinks; on slow-flush storage `hot1` is capped near `1 / commit_latency` because each update waits for the previous holder's commit.

### Break it

Make the denormalized copy lie, then quantify the repair:

```sql
UPDATE products SET title = 'RENAMED' WHERE id = 7;
SELECT count(*) FROM order_wide WHERE items @> '[{"p": 7}]';          -- stale copies of product 7
EXPLAIN (ANALYZE) UPDATE order_wide w SET items = (
   SELECT jsonb_agg(CASE WHEN x->>'p' = '7' THEN jsonb_set(x, '{t}', '"RENAMED"') ELSE x END)
   FROM jsonb_array_elements(w.items) x)
WHERE w.items @> '[{"p": 7}]';
```
The `@>` predicate has no GIN index, so the count is a sequential scan of the entire table. Record the time and the number of rewritten rows: this is the "update anomaly" priced in milliseconds. (Reference run, 1M orders, a popular product that appears in 14,564 orders: the count took 390 ms by sequential scan, the repair `UPDATE` 1.2 s and 14,564 rewritten rows; after the GIN index (4 s to build) the count took 11 ms.) Then add `CREATE INDEX ON order_wide USING gin (items jsonb_path_ops);` and repeat; observe the cost moving from the scan to index maintenance on every future write.

### Reflection

1. Q1 gained little from denormalization once the index existed, and D3 gained nothing. Which of the three queries justified a denormalized structure under the lesson's four conditions (5.1), and what consistency mechanism would you choose for it?
2. `unit_price_cents` on `order_items` is already denormalized from `products.price_cents`. Why is that copy correct but the `titles` copy in `order_wide` risky?
3. Why does the summary table give a slightly different answer for the boundary day, and which product requirement decides whether that is acceptable?

### Cleanup

```sql
DROP TABLE order_wide, daily_category_revenue, daily_product_units, hot1, hot16;
DROP SEQUENCE lab2_seq;
```
(Orders and items inserted by the write benchmark stay; they are harmless. `DELETE FROM order_items WHERE order_id >= 2000000000; DELETE FROM orders WHERE id >= 2000000000;` removes them.)

---

## Lab 3: bigint versus UUIDv4 versus UUIDv7 keys

### Goal

Measure, not assert, the cost of random primary keys: insert throughput, index size and leaf density, and WAL volume, for three key types on identical tables.

### Setup

```sql
CREATE SCHEMA lab3;
SET search_path = lab3, public;
CREATE EXTENSION IF NOT EXISTS pgstattuple SCHEMA public;
\timing on
\set n 1000000
-- full path: \set n 20000000

-- UUIDv7 (RFC 9562): 48-bit Unix ms | version 7 | 12 bits rand_a | variant 10 | 62 random bits.
-- Here rand_a carries the sub-millisecond fraction (4096 steps per ms), which keeps keys generated in a burst in order.
CREATE FUNCTION uuid_v7() RETURNS uuid LANGUAGE sql VOLATILE AS $$
  SELECT (lpad(to_hex(floor(x.t)::bigint), 12, '0') || '7' || lpad(to_hex(floor((x.t - floor(x.t)) * 4096)::int), 3, '0')
          || to_hex(8 + (get_byte(x.r, 15) & 3)) || substr(encode(x.r, 'hex'), 1, 15))::uuid
  FROM (SELECT extract(epoch FROM clock_timestamp()) * 1000 AS t, uuid_send(gen_random_uuid()) AS r) x $$;

-- The simple variant (ms clock, the rest random): used in "Break it" to show what a burst of keys inside one millisecond does.
CREATE FUNCTION uuid_v7_ms() RETURNS uuid LANGUAGE sql VOLATILE AS $$
  SELECT encode(set_bit(set_bit(
    overlay(uuid_send(gen_random_uuid()) PLACING substring(int8send((extract(epoch FROM clock_timestamp()) * 1000)::bigint) FROM 3) FROM 1 FOR 6),
    52, 1), 53, 1), 'hex')::uuid $$;

CREATE TABLE t_bigint (id bigint PRIMARY KEY, payload text NOT NULL);
CREATE TABLE t_v4     (id uuid   PRIMARY KEY, payload text NOT NULL);
CREATE TABLE t_v7     (id uuid   PRIMARY KEY, payload text NOT NULL);
SELECT uuid_v7(), substr(uuid_v7()::text, 15, 1) AS version_nibble, substr(uuid_v7()::text, 20, 1) IN ('8','9','a','b') AS variant_ok;   -- 7, true
SELECT bool_and(a < b) AS monotone FROM (SELECT uuid_v7() a, uuid_v7() b FROM generate_series(1, 1000)) s;   -- true: later call sorts after
```

Key generation is kept out of the measurement: the keys are pre-generated, in generation order, into unlogged staging tables, and then inserted with an `INSERT ... SELECT` (a sequential scan of staging returns them in generation order, so v7 arrives time-ordered and v4 arrives random).

```sql
CREATE UNLOGGED TABLE k_bigint AS SELECT g::bigint AS id FROM generate_series(1, :n) g;
CREATE UNLOGGED TABLE k_v4     AS SELECT gen_random_uuid()  AS id FROM generate_series(1, :n);
CREATE UNLOGGED TABLE k_v7     AS SELECT uuid_v7()          AS id FROM generate_series(1, :n);
ANALYZE k_bigint; ANALYZE k_v4; ANALYZE k_v7;
```

(Postgres 16 has no built-in `uuidv7()`. The function above puts the microsecond-resolution clock fraction into `rand_a`, a monotonic-enough variant that RFC 9562 allows. It is not strictly monotonic across sessions: two backends can generate in the same microsecond. `uuid_v7_ms()` keeps only the millisecond clock, so keys generated within one millisecond are in random order relative to each other.)

The payload is a fixed 100-byte string so heap size is equal across variants; `sdm` adds nothing here because these tables are about key behaviour, not data shape.

### Tasks

1. Run the measured insert for each table (paste the block three times, setting `\set tbl`/`\set src` to `t_bigint`/`k_bigint`, `t_v4`/`k_v4`, `t_v7`/`k_v7`). `CHECKPOINT` first so each run starts with the same full-page-write state:
   ```sql
   \set tbl t_v4
   \set src k_v4
   CHECKPOINT;
   SELECT pg_current_wal_lsn() AS l0 \gset
   INSERT INTO :tbl SELECT id, repeat('x', 100) FROM :src;
   SELECT pg_size_pretty(pg_current_wal_lsn() - :'l0'::pg_lsn) AS wal_written;
   ```
   Record the time from `\timing` and compute rows/s. (The first statement, `CREATE UNLOGGED TABLE k_*`, is not part of the measurement.)
2. Sizes and density:
   ```sql
   SELECT 't_bigint' t, pg_size_pretty(pg_relation_size('t_bigint')) heap, pg_size_pretty(pg_relation_size('t_bigint_pkey')) idx, (pgstatindex('t_bigint_pkey')).avg_leaf_density
   UNION ALL SELECT 't_v4', pg_size_pretty(pg_relation_size('t_v4')), pg_size_pretty(pg_relation_size('t_v4_pkey')), (pgstatindex('t_v4_pkey')).avg_leaf_density
   UNION ALL SELECT 't_v7', pg_size_pretty(pg_relation_size('t_v7')), pg_size_pretty(pg_relation_size('t_v7_pkey')), (pgstatindex('t_v7_pkey')).avg_leaf_density;
   ```
3. Locality: how well does the key order match the physical order?
   ```sql
   SELECT tablename, attname, correlation FROM pg_stats WHERE schemaname = 'lab3' AND attname = 'id' ORDER BY 1;   -- run ANALYZE first
   ```
4. Rebuild and compare the best case: `REINDEX INDEX t_v4_pkey; REINDEX INDEX t_bigint_pkey;` then the sizes again. A fresh build produces the best case; the incrementally built index is what production looks like.
5. Batched OLTP-style inserts with `pgbench` (100 rows per transaction, 8 clients, 30 s):
   ```sh
   pg -c "CREATE SEQUENCE IF NOT EXISTS lab3.seq_b START 10000000000"    # keeps bigint keys clear of task 1's keys
   for t in t_bigint t_v4 t_v7; do
     case $t in t_bigint) key='nextval('"'"'lab3.seq_b'"'"')' ;; t_v4) key='gen_random_uuid()' ;; t_v7) key='lab3.uuid_v7()' ;; esac
     pgfile ins_$t.sql <<EOF
   INSERT INTO lab3.$t SELECT $key, repeat('x', 100) FROM generate_series(1, 100);
   EOF
     pgb -n -f /tmp/ins_$t.sql -c 8 -j 4 -T 30 | grep -E 'tps|latency average'
   done
   ```
   Multiply tps by 100 for rows/s. Ignore the first number you see per table: indexes keep growing across runs, so run each table once only.
6. Cost of a 16-byte key in a child table (the FK-propagation point in lesson 6.2): create `child_bigint(parent bigint, ...)` and `child_uuid(parent uuid, ...)` with 3 rows per parent referencing `t_bigint`/`t_v4`, plus an index on `parent`, and compare index sizes (expect about 1.3x to 1.5x larger for UUID).

### What to measure

Seconds and rows/s for the 1M bulk insert; WAL bytes; heap and index sizes; `avg_leaf_density`; `correlation`; tps in task 5; child index sizes.

### Expected observations

* Index size at 1M rows (quick path; measured on one laptop, structural and hardware-independent): `t_bigint_pkey` 21 MB (`avg_leaf_density` 90); `t_v7_pkey` 30 MB (density 90; 28 B entries versus 20 B: 1.4x); `t_v4_pkey` 38 MB (density 72; 1.8x of bigint). Allow plus or minus 10% around these.
* Heap size is identical for the two UUID tables and 8 B per row smaller for bigint: 135 MB (bigint) versus 142 MB (UUID), about 5%.
* Bulk insert time for 1M rows (hardware-dependent; ratios are the finding): bigint 1.8 s; v7 1.9 s (within about 10%); v4 4.1 s (1.5x to 3x of bigint even though everything is in cache: random leaf access defeats CPU caches and causes splits of non-rightmost pages).
* WAL for the bulk insert: bigint 224 MB, v7 240 MB, v4 254 MB. The difference is small (v4 about 1.05x to 1.3x of bigint) because on a freshly created table every heap page is new and the heap WAL dominates; the full-page-image penalty of random index access grows with index size relative to the checkpoint interval. Expect a clearer WAL gap when the table is already large and you insert a further batch after a checkpoint (try `\set n 1000000` again on the populated tables).
* `pgbench` with 100-row batches, 8 clients (rows/s = tps x 100): bigint about 350k rows/s, v4 about 210k, v7 about 230k on the reference run (v7 pays for the SQL generator function; generate in the application and the v7 gap closes). Hardware-dependent; v4 should be the slowest and bigint the fastest.
* On the **full path** (20M rows: the v4 index is about 780 MB against 256 MB `shared_buffers`) the v4 table slows further once the index exceeds RAM: expect 2x to 6x slower than bigint or v7, with `Buffers: read` and `pg_stat_io` reads visibly higher. With abundant OS page cache the penalty shrinks, with a network disk it grows.
* Correlation: bigint and v7 about 1.0; v4 about 0 (measured 0.0007).
* Child index: UUID parent column index about 1.3x to 1.5x of bigint.

### Break it

First, a burst. Generate keys with the millisecond-only function and compare density: a bulk load generates hundreds of keys per millisecond, and within a millisecond their order is random.

```sql
CREATE UNLOGGED TABLE k_v7ms AS SELECT uuid_v7_ms() AS id FROM generate_series(1, :n);
CREATE TABLE t_v7ms (id uuid PRIMARY KEY, payload text NOT NULL);
INSERT INTO t_v7ms SELECT id, repeat('x', 100) FROM k_v7ms;
SELECT pg_size_pretty(pg_relation_size('t_v7ms_pkey')) AS idx, (pgstatindex('t_v7ms_pkey')).avg_leaf_density;
```
Compare with `t_v7_pkey`. A real OLTP system generating one id per few milliseconds sees almost none of this effect; a bulk import does.

Second, reduce memory so the effect appears on the quick path: `ALTER SYSTEM SET shared_buffers = '16MB';` (restart needed: `docker compose -f infra/compose/postgres.yml restart`, then `\c`), truncate the three tables, drop and recreate the `k_*` staging tables with `\set n 3000000`, and repeat task 1. Also try storing the UUID as `text` (`id text PRIMARY KEY DEFAULT gen_random_uuid()::text`) and compare index size: the 36-character text key makes each index entry about 8 + 37 + padding = 48 B rather than 24 B. Restore with `ALTER SYSTEM RESET shared_buffers;` and a restart.

### Reflection

1. Your numbers show v7 close to bigint on the keys-in-order load, and the burst experiment shows it can lose that when many keys share a millisecond. What does v7 still leak, and what does it still not give you that a database-generated bigint gives (hint: lesson 6.2 sequence caveats and the shard-merge row)?
2. At what table size does the quick-path conclusion "v4 is only a little slower" stop being true on your machine, and which two numbers predict it (index size and available cache)?
3. `uuid_v7_ms()` is not monotonic within a millisecond. Estimate how many keys per millisecond your bulk load generated (`1M / seconds / 1000`), and say at what insert rate per millisecond the density penalty disappears.

### Cleanup

`DROP SCHEMA lab3 CASCADE;` (and reset `shared_buffers` if you changed it).

---

## Lab 4: Closure table versus adjacency-list recursive CTE on a 1M-node tree

### Goal

Quantify the trade in lesson 9.1: the closure table turns recursion into an index lookup at roughly 10x the storage and a more expensive subtree move.

### Setup

There is no `sdm` tree generator; the tree is built in SQL for both paths (this is the only lab where there is no `sdm` variant). A 4-ary tree of 1M nodes has depth 10 and mean depth about 9.5, so closure rows are about N x 10.5.

```sql
CREATE SCHEMA lab4;
SET search_path = lab4, public;
\timing on
\set n_nodes 1000000
-- full path: \set n_nodes 5000000

CREATE TABLE node (id bigint PRIMARY KEY, parent_id bigint REFERENCES node(id), name text NOT NULL);
-- Node i's parent is (i+2)/4 (integer division): 2..5 -> 1, 6..9 -> 2, ... fan-out 4.
INSERT INTO node SELECT g, CASE WHEN g = 1 THEN NULL ELSE (g + 2) / 4 END, 'n' || g FROM generate_series(1, :n_nodes) g;
CREATE INDEX node_parent ON node (parent_id);

CREATE TABLE closure (ancestor bigint NOT NULL, descendant bigint NOT NULL, depth int NOT NULL);
INSERT INTO closure
WITH RECURSIVE up AS (
  SELECT id AS descendant, id AS ancestor, 0 AS depth FROM node
  UNION ALL
  SELECT up.descendant, n.parent_id, up.depth + 1 FROM up JOIN node n ON n.id = up.ancestor WHERE n.parent_id IS NOT NULL)
SELECT ancestor, descendant, depth FROM up;
ALTER TABLE closure ADD PRIMARY KEY (ancestor, descendant);
CREATE INDEX closure_desc ON closure (descendant, ancestor);
ANALYZE;
SELECT count(*) AS closure_rows, round(count(*)::numeric / :n_nodes, 2) AS rows_per_node FROM closure;
SELECT pg_size_pretty(pg_total_relation_size('node')) node, pg_size_pretty(pg_total_relation_size('closure')) closure;
```

Three subtree roots of very different size. The tree is deterministic, so the sizes are the same for everyone at 1M nodes: node 10 has a subtree of 87,381 nodes, node 100 has 5,461, node 1000 has 341 (the last level of the tree is only 62% full, so the sizes are not simply N / 4^depth).

```sql
SELECT r AS root, (SELECT count(*) FROM closure WHERE ancestor = r) AS subtree_size FROM (VALUES (10), (100), (1000)) v(r);
\set leaf 999999
```

### Tasks

1. Subtree query by recursive CTE (adjacency), for each of the three roots (change `\set root`):
   ```sql
   \set root 1000
   EXPLAIN (ANALYZE, BUFFERS)
   WITH RECURSIVE sub AS (
     SELECT id, parent_id, 0 AS depth FROM node WHERE id = :root
     UNION ALL SELECT c.id, c.parent_id, s.depth + 1 FROM node c JOIN sub s ON c.parent_id = s.id)
   SELECT count(*), max(depth) FROM sub;
   ```
2. The same via the closure table:
   ```sql
   EXPLAIN (ANALYZE, BUFFERS)
   SELECT count(*), max(c.depth) FROM closure c WHERE c.ancestor = :root;
   ```
   and the join form that returns node rows: `SELECT n.* FROM closure c JOIN node n ON n.id = c.descendant WHERE c.ancestor = :root;`
3. Ancestors of a deep leaf (`\set leaf 999999`): recursive CTE walking `parent_id` upward versus `SELECT ancestor FROM closure WHERE descendant = :leaf ORDER BY depth`.
4. Insert a new leaf. Adjacency: one row. Closure: `D+1` rows:
   ```sql
   BEGIN;
   INSERT INTO node VALUES (:n_nodes + 1, :leaf, 'new');
   INSERT INTO closure SELECT ancestor, :n_nodes + 1, depth + 1 FROM closure WHERE descendant = :leaf
   UNION ALL SELECT :n_nodes + 1, :n_nodes + 1, 0;
   COMMIT;
   ```
5. Move the subtree rooted at 1000 under node 2 (not inside its own subtree: node 2 is not a descendant of 1000). Adjacency: `UPDATE node SET parent_id = 2 WHERE id = 1000;`. Closure (the standard two-step: delete the paths from outside ancestors, add the paths from the new ancestors):
   ```sql
   \set s 1000
   \set p 2
   BEGIN;
   DELETE FROM closure WHERE descendant IN (SELECT descendant FROM closure WHERE ancestor = :s)
                         AND ancestor   IN (SELECT ancestor   FROM closure WHERE descendant = :s AND ancestor <> :s);
   INSERT INTO closure SELECT sup.ancestor, sub.descendant, sup.depth + sub.depth + 1
   FROM closure sup CROSS JOIN closure sub WHERE sup.descendant = :p AND sub.ancestor = :s;
   UPDATE node SET parent_id = :p WHERE id = :s;
   COMMIT;
   ```
   Time each side; `EXPLAIN (ANALYZE)` the closure `DELETE`. Verify consistency afterward:
   ```sql
   SELECT count(*) FROM closure WHERE descendant = :s;     -- 3: itself, node 2, node 1
   SELECT count(*) FROM closure WHERE ancestor = :s;       -- 341: unchanged subtree size
   ```
6. Storage: report the `pg_total_relation_size` of `node` (heap + 2 indexes) versus `closure` (heap + 2 indexes) and the ratio.

### What to measure

Per root: CTE time and closure time; buffers; rows. Ancestor query times; insert-leaf time; move-subtree time; size ratio.

### Expected observations (hardware-dependent times, structural ratios)

* `closure` rows at 1M nodes: 10,533,970 (10.53 per node; deterministic). Sizes measured (heap plus both indexes each): `node` 83 MB, `closure` 1,158 MB: 14x. Build time on the reference machine: closure insert 16 s, primary key 5 s, second index 5 s (hardware-dependent). The lesson's "about 10x" is the right order; the exact ratio is higher because the closure has two indexes over every row.
* Subtree count, warm cache (reference machine, hardware-dependent): node 1000 (341 nodes): CTE 2.5 to 3 ms, closure 0.7 to 2 ms; node 100 (5,461 nodes): CTE 6 to 9 ms, closure 3 to 14 ms; node 10 (87,381 nodes): CTE 70 to 80 ms, closure 14 ms warm (about 41 ms on the first, cold run). `VACUUM closure` first so the index-only scan can skip the heap. The honest result: on a shallow, fan-out-4 tree a recursive CTE backed by an index on `parent_id` is competitive; the closure wins by 1x to 5x on counts and aggregates, and by more as the subtree grows or the tree deepens (a recursive CTE does one index probe per node; the closure does one range scan). If you need the node rows, `closure JOIN node` costs about as much as the CTE (100 to 130 ms for node 10).
* Ancestors of a depth-10 leaf (node 999999): CTE 0.1 to 4 ms (10 probes, cold or warm), closure 0.1 to 0.8 ms. Nearly equal in absolute terms: the closure advantage is in subtrees, not ancestors.
* Insert leaf: closure statement time about 3x to 10x the adjacency insert but still well below 1 ms (11 closure rows and 2 index entries each).
* Move the subtree rooted at 1000 (depth 5, 341 nodes) under node 2 (depth 1, so two ancestors: nodes 2 and 1): the closure `DELETE` removes 341 x 5 = 1,705 rows and the insert adds 341 x 2 = 682 rows. Adjacency: 0.1 to 0.5 ms. Closure: `DELETE` 20 to 300 ms (277 ms measured; the `IN (subquery)` form is the slow part), insert 2 to 5 ms. Moving node 10 (depth 2, 87,381 nodes) deletes and reinserts about 175,000 rows each way: seconds. After the move, `SELECT count(*) FROM closure WHERE descendant = 1000` is 3 (itself, node 2, node 1).

### Break it

Create a cycle in the adjacency list and watch the CTE:
```sql
UPDATE node SET parent_id = 1000 WHERE id = 1;        -- node 1 (the root) becomes a child of its own descendant
SET statement_timeout = '5s';
WITH RECURSIVE sub AS (SELECT id, 0 AS d FROM node WHERE id = 1 UNION ALL SELECT c.id, s.d + 1 FROM node c JOIN sub s ON c.parent_id = s.id) SELECT count(*) FROM sub;
```
It runs until the statement timeout (`UNION ALL` never converges). Fix it two ways. First, `CYCLE` in the CTE (PG14+); it stops at the repeat and flags it:
```sql
WITH RECURSIVE sub AS (SELECT id, 0 AS d FROM node WHERE id = 1 UNION ALL SELECT c.id, s.d + 1 FROM node c JOIN sub s ON c.parent_id = s.id)
CYCLE id SET is_cycle USING path
SELECT count(*) FILTER (WHERE NOT is_cycle) AS nodes, count(*) FILTER (WHERE is_cycle) AS cycle_hits FROM sub;
```
Second, prevent it: a trigger or `CHECK` that rejects a move whose new parent is in the closure of the moved node (`EXISTS (SELECT 1 FROM closure WHERE ancestor = NEW.id AND descendant = NEW.parent_id)`; run it by hand for the bad move above and it returns true). Then undo the damage with `UPDATE node SET parent_id = NULL WHERE id = 1;` before running anything else. Note that the closure table makes cycle detection a one-index-lookup check.

### Reflection

1. Which of the five models in lesson 9.1 would you choose for (a) a comment thread, (b) an org chart with "all reports of X, rolled up", (c) a category tree that is edited weekly and read 10^6 times a day? Defend with your numbers.
2. The closure table is a derived structure. List three ways it can disagree with `node.parent_id` and the mechanism that prevents each (trigger, constraint, reconciliation job).
3. What changes if the tree is deep and narrow (a linked list of 1M nodes)? Predict closure size, then reason about CTE cost.

### Cleanup

`DROP SCHEMA lab4 CASCADE;`

---

## Lab 5: JSONB versus columns versus EAV

### Goal

Model the same product attributes three ways and compare query plans, estimate quality, index sizes, storage and update cost.

### Setup

Attributes per product: `brand` (50 values, skewed), `color` (10), `size` (6), `weight_g` (50 to 5,050), correlated enough to make estimates interesting (brand predicts color a little). Reuse the Lab 1 products if you have them (`shop.products` has `category`, `price_cents`, `stock`), or generate fresh ones here; the data below is generated in SQL for all three shapes from one source so the three tables hold identical facts.

```sql
CREATE SCHEMA lab5;
SET search_path = lab5, public;
\timing on
\set n 1000000
-- full path: \set n 10000000
SELECT setseed(0.42);

CREATE TABLE p_cols (
  id bigint PRIMARY KEY, weight_g int NOT NULL, brand text NOT NULL, color text NOT NULL, size text NOT NULL);
INSERT INTO p_cols
SELECT g, 50 + floor(r.d * 5000)::int,
       'brand' || (1 + floor(50 * r.a ^ 2)::int),
       (ARRAY['red','blue','green','black','white','grey','pink','gold','teal','tan'])[1 + ((floor(50 * r.a ^ 2)::int + floor(10 * r.b ^ 3)::int) % 10)],
       (ARRAY['XS','S','M','L','XL','XXL'])[1 + floor(6 * r.c)::int]
FROM generate_series(1, :n) g, LATERAL (SELECT random() a, random() b, random() c, random() d WHERE g IS NOT NULL OFFSET 0) r;

CREATE TABLE p_json AS
SELECT id, jsonb_build_object('brand', brand, 'color', color, 'size', size, 'weight_g', weight_g) AS attrs FROM p_cols;
ALTER TABLE p_json ADD PRIMARY KEY (id);

CREATE TABLE p_eav (product_id bigint NOT NULL, attr text NOT NULL, value text NOT NULL);
INSERT INTO p_eav SELECT id, 'brand', brand FROM p_cols UNION ALL SELECT id, 'color', color FROM p_cols
                  UNION ALL SELECT id, 'size', size FROM p_cols UNION ALL SELECT id, 'weight_g', weight_g::text FROM p_cols;
ALTER TABLE p_eav ADD PRIMARY KEY (product_id, attr);
ANALYZE;
```

The target query: "count products with brand = `brand3`, colour = `red`, and weight between 1,000 and 2,000 g":

```sql
-- columns
EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM p_cols WHERE brand = 'brand3' AND color = 'red' AND weight_g BETWEEN 1000 AND 2000;
-- jsonb
EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM p_json WHERE attrs->>'brand' = 'brand3' AND attrs->>'color' = 'red' AND (attrs->>'weight_g')::int BETWEEN 1000 AND 2000;
-- EAV (one self-join per attribute)
EXPLAIN (ANALYZE, BUFFERS)
SELECT count(*) FROM p_eav b JOIN p_eav c ON c.product_id = b.product_id AND c.attr = 'color' AND c.value = 'red'
                         JOIN p_eav w ON w.product_id = b.product_id AND w.attr = 'weight_g' AND w.value::int BETWEEN 1000 AND 2000
WHERE b.attr = 'brand' AND b.value = 'brand3';
```

### Tasks

1. **No secondary indexes.** Run the three queries. Record time, plan shape, and for each the estimated versus actual rows at the filter node. Note that `p_cols` has per-column statistics (and the planner multiplies independent selectivities); JSONB expressions have none, so the planner uses defaults for `attrs->>'x' = const`.
2. **Add the right index for each shape** and rerun:
   ```sql
   CREATE INDEX ON p_cols (brand, color, weight_g);
   CREATE INDEX ON p_json USING gin (attrs jsonb_path_ops);
   CREATE INDEX ON p_eav (attr, value, product_id);
   ANALYZE;
   ```
   The GIN index serves containment: rewrite the JSONB query as `attrs @> '{"brand":"brand3","color":"red"}' AND (attrs->>'weight_g')::int BETWEEN 1000 AND 2000` and compare with the expression form. Note that `->>` equality does not use a `jsonb_path_ops` GIN index.
3. **Promote hot keys (lesson 9.4):**
   ```sql
   ALTER TABLE p_json ADD COLUMN brand text GENERATED ALWAYS AS (attrs->>'brand') STORED;   -- rewrites the table: time it
   CREATE INDEX ON p_json (brand);  ANALYZE p_json;
   EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM p_json WHERE brand = 'brand3';
   ```
   And an expression index as the cheaper alternative (note that `ANALYZE` now collects statistics for that expression, which fixes the estimate):
   ```sql
   EXPLAIN (ANALYZE) SELECT count(*) FROM p_json WHERE attrs->>'color' = 'red';      -- before: record estimated vs actual rows
   CREATE INDEX ON p_json ((attrs->>'color'));  ANALYZE p_json;                       -- rewrites nothing, adds an index and expression statistics
   EXPLAIN (ANALYZE) SELECT count(*) FROM p_json WHERE attrs->>'color' = 'red';      -- after
   ```
4. **Sizes:** table and index sizes for the three shapes (`pg_total_relation_size`, `pg_indexes_size`).
5. **Update cost.** Update one attribute for 100,000 rows in each shape and compare time and `n_dead_tup`/WAL:
   ```sql
   SELECT pg_current_wal_lsn() AS l0 \gset
   UPDATE p_cols SET color = 'red' WHERE id <= 100000;
   SELECT pg_size_pretty(pg_current_wal_lsn() - :'l0'::pg_lsn);
   -- jsonb:  UPDATE p_json SET attrs = jsonb_set(attrs, '{color}', '"red"') WHERE id <= 100000;
   -- eav:    UPDATE p_eav SET value = 'red' WHERE attr = 'color' AND product_id <= 100000;
   ```
6. **Integrity.** Try to insert `weight_g = 'heavy'`, a misspelled key `colour`, and a missing attribute in each shape. Count how many are rejected by the database without extra work.

### What to measure

Plan nodes and times; estimated versus actual rows at the filter; index sizes; table sizes; update time and WAL.

### Expected observations

* Without secondary indexes, 1M rows, reference machine: columns 100 ms and JSONB 107 ms (both parallel sequential scans, JSONB evaluating three `->>` extractions and a cast per row), EAV 420 ms (a scan of the 4M-row table for `brand` followed by two index probes per match; 4x slower than columns, and it gets worse with more attributes in the predicate).
* Estimates for the target query (actual 311 rows): columns estimate about 1,200 rows (4x high: the planner multiplies the independent selectivities of `brand` and `color`, which are correlated here; `CREATE STATISTICS ... (dependencies)` improves it); JSONB estimates **1 row** (the default selectivity for an expression with no statistics), a 300x underestimate. For the single predicate `attrs->>'color' = 'red'` (actual 225,200 rows) the estimate before the expression index is about 6,250 (36x low); after `CREATE INDEX ... ((attrs->>'color')); ANALYZE` it is 226,000, within 1%. A wrong estimate picks the wrong plan (nested loops where a hash join belongs), so this matters beyond reporting.
* Sizes at 1M rows (heap / indexes created in task 2 and 3): `p_cols` 63 MB / 54 MB; `p_json` 124 MB / 38 MB (about 2x the column heap: key names are repeated in every row's JSONB); `p_eav` 193 MB / 276 MB (4M rows with a PK and a three-column index: 3x the total of the columns table). The GIN index is small here (about 20 MB of the 38 MB), but see the update cost.
* Indexed query times, warm (cold runs 5x to 20x slower on the first execution): columns 0.2 to 4 ms (index-only scan on the composite); JSONB containment `@>` with GIN 6 to 40 ms (GIN narrows by brand and color, the heap recheck evaluates the weight cast); JSONB `->>` forms 85 to 115 ms (no usable index for the three-way predicate, still a sequential scan); EAV 70 to 140 ms (a 45k-row `brand3` slice joined twice).
* Update of 100,000 rows of one attribute (time / WAL): columns 0.55 s / 29 MB; EAV 0.8 s / 56 MB; JSONB with GIN and expression indexes 1.1 s / 60 MB. Ordering is columns < EAV < JSONB: the JSONB update rewrites the whole value and maintains the GIN and expression indexes. Hardware-dependent in absolute value; the ratio is stable.
* Integrity: columns reject all three bad inserts if you declared `NOT NULL`, types and a `CHECK`; JSONB rejects none; EAV rejects none (everything is text).

### Break it

Hide a skew from the planner, then repair it, then look at TOAST:
```sql
UPDATE p_json SET attrs = jsonb_set(attrs, '{brand}', '"brandX"') WHERE id % 20 = 0;      -- 5% of rows, no ANALYZE yet
EXPLAIN (ANALYZE) SELECT count(*) FROM p_json WHERE brand = 'brandX';                      -- stale statistics: estimated 1 row, actual 50,000 (reference run)
ANALYZE p_json;
EXPLAIN (ANALYZE) SELECT count(*) FROM p_json WHERE brand = 'brandX';

INSERT INTO p_json (id, attrs) SELECT -1, jsonb_build_object('notes', string_agg(md5(random()::text), '')) FROM generate_series(1, 100);   -- a 3.2 KB value that does not compress
SELECT pg_size_pretty(pg_relation_size(reltoastrelid)) AS toast_size FROM pg_class WHERE relname = 'p_json';
```
Note the stale estimate before `ANALYZE` and that the large value lands in the TOAST table (every row of `p_json` stays inline). Updating a single key of a TOASTed value rewrites the whole value.

### Reflection

1. Which attributes of a real marketplace catalog would you keep as columns, which as JSONB, and why would nothing be EAV?
2. A generated column and an expression index both make `brand` fast. When does the generated column win (hint: you need FKs, `NOT NULL`, or to expose it to an ORM) and when does the expression index win?
3. Give the failure mode of each shape in one sentence.

### Cleanup

`DROP SCHEMA lab5 CASCADE;`

---

## Lab 6: Exclusion constraint versus double booking under two concurrent sessions

### Goal

Reproduce a time-of-check/time-of-use race with a naive check, then show that `FOR UPDATE` and an exclusion constraint prevent it, and measure how many bookings each approach accepts and rejects under concurrency.

### Setup

```sql
CREATE SCHEMA lab6;
SET search_path = lab6, public;
CREATE EXTENSION IF NOT EXISTS btree_gist SCHEMA public;
\timing on
\set n_rooms 100
\set n_days 1000
-- full path: \set n_rooms 1000  \set n_days 5000   (5M existing bookings)

CREATE TABLE rooms (id bigint PRIMARY KEY, name text NOT NULL);
INSERT INTO rooms SELECT g, 'room' || g FROM generate_series(1, :n_rooms) g;

CREATE TABLE bookings_naive (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, room_id bigint NOT NULL REFERENCES rooms(id),
  guest_id bigint NOT NULL, during tstzrange NOT NULL, status text NOT NULL DEFAULT 'confirmed');
CREATE INDEX ON bookings_naive USING gist (room_id, during);

CREATE TABLE bookings (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, room_id bigint NOT NULL REFERENCES rooms(id),
  guest_id bigint NOT NULL, during tstzrange NOT NULL, status text NOT NULL DEFAULT 'confirmed'
    CHECK (status IN ('held','confirmed','cancelled')),
  CHECK (NOT isempty(during) AND NOT lower_inf(during) AND NOT upper_inf(during)),
  EXCLUDE USING gist (room_id WITH =, during WITH &&) WHERE (status IN ('held','confirmed')));

-- Pre-existing, non-overlapping history: one 1-day booking per room per day, days 0..n_days-1 (base date 2026-01-01).
INSERT INTO bookings (room_id, guest_id, during)
SELECT r.id, 1 + (r.id * d) % 1000, tstzrange(timestamptz '2026-01-01' + d * interval '1 day', timestamptz '2026-01-01' + (d + 1) * interval '1 day')
FROM rooms r, generate_series(0, :n_days - 1) d WHERE (r.id + d) % 2 = 0;       -- half the nights, so gaps exist
INSERT INTO bookings_naive (room_id, guest_id, during, status) SELECT room_id, guest_id, during, status FROM bookings;
ANALYZE;
```

Three booking functions. Each books room `p_room` for `p_len` days starting `p_day` days after the base date and returns true on success. The naive one sleeps 5 ms between check and insert to widen the race window to something reproducible (a real system has a smaller window and the same bug):

```sql
CREATE FUNCTION book_naive(p_room bigint, p_day int, p_len int) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE r tstzrange := tstzrange(timestamptz '2026-01-01' + p_day * interval '1 day', timestamptz '2026-01-01' + (p_day + p_len) * interval '1 day');
BEGIN
  IF EXISTS (SELECT 1 FROM bookings_naive WHERE room_id = p_room AND during && r AND status = 'confirmed') THEN RETURN false; END IF;
  PERFORM pg_sleep(0.005);
  INSERT INTO bookings_naive (room_id, guest_id, during) VALUES (p_room, 1, r);
  RETURN true;
END $$;

CREATE FUNCTION book_lock(p_room bigint, p_day int, p_len int) RETURNS boolean LANGUAGE plpgsql AS $$
DECLARE r tstzrange := tstzrange(timestamptz '2026-01-01' + p_day * interval '1 day', timestamptz '2026-01-01' + (p_day + p_len) * interval '1 day');
BEGIN
  PERFORM 1 FROM rooms WHERE id = p_room FOR UPDATE;                 -- serialize per room
  IF EXISTS (SELECT 1 FROM bookings_naive WHERE room_id = p_room AND during && r AND status = 'confirmed') THEN RETURN false; END IF;
  PERFORM pg_sleep(0.005);
  INSERT INTO bookings_naive (room_id, guest_id, during) VALUES (p_room, 1, r);
  RETURN true;
END $$;

CREATE FUNCTION book_excl(p_room bigint, p_day int, p_len int) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  PERFORM pg_sleep(0.005);
  INSERT INTO bookings (room_id, guest_id, during)
  VALUES (p_room, 1, tstzrange(timestamptz '2026-01-01' + p_day * interval '1 day', timestamptz '2026-01-01' + (p_day + p_len) * interval '1 day'));
  RETURN true;
EXCEPTION WHEN exclusion_violation THEN RETURN false;
END $$;
```

(`book_lock` and `book_naive` write the same table; reset it between runs, see Cleanup of each run below.)

### Tasks

1. **Manual race, two terminals** (`pgi` in each; both `SET search_path = lab6, public;`). Pick a free window: day 5000 is past all history, room 1. Interleave exactly as numbered:

   Session A:
   ```sql
   BEGIN;
   SELECT count(*) FROM bookings_naive WHERE room_id = 1 AND during && tstzrange('2030-01-01','2030-01-04') AND status = 'confirmed';   -- 0  (step 1)
   ```
   Session B:
   ```sql
   BEGIN;
   SELECT count(*) FROM bookings_naive WHERE room_id = 1 AND during && tstzrange('2030-01-01','2030-01-04') AND status = 'confirmed';   -- 0  (step 2)
   ```
   Session A: `INSERT INTO bookings_naive (room_id, guest_id, during) VALUES (1, 100, tstzrange('2030-01-01','2030-01-04')); COMMIT;` (step 3)
   Session B: `INSERT INTO bookings_naive (room_id, guest_id, during) VALUES (1, 200, tstzrange('2030-01-02','2030-01-05')); COMMIT;` (step 4)

   Both succeed. Confirm the double booking:
   ```sql
   SELECT a.id, b.id, a.during, b.during FROM bookings_naive a JOIN bookings_naive b ON a.room_id = b.room_id AND a.id < b.id AND a.during && b.during;
   ```
2. **Same race with the constraint.** Repeat with table `bookings`. Session A: `BEGIN; INSERT ... (1, 100, tstzrange('2030-01-01','2030-01-04'));` (do not commit). Session B: `BEGIN; INSERT ... (1, 200, tstzrange('2030-01-02','2030-01-05'));` and observe that B **blocks** (it is waiting for A's uncommitted index entry). In A run `COMMIT;`: B fails with `ERROR: conflicting key value violates exclusion constraint` (SQLSTATE `23P01`). Repeat, but `ROLLBACK` in A: B now succeeds. Verify back-to-back works: insert `[2030-01-04, 2030-01-06)` (starts where A's range ended): it must succeed because ranges are half-open.
3. **Concurrency harness.** 8 clients for 15 s on 5 hot rooms (`\set room random(1,5)`; windows start in `[days 5000..5059]`, past the preloaded history, length 1 to 3 days):
   ```sh
   for m in naive lock excl; do
     pgfile b_$m.sql <<EOF
   \set room random(1, 5)
   \set day random(5000, 5059)
   \set len random(1, 3)
   SELECT lab6.book_$m(:room, :day, :len);
   EOF
   done
   pg -c "TRUNCATE lab6.bookings_naive"                       # only the naive/lock runs use this table; keep the history if you want it: reinsert later
   pgb -n -f /tmp/b_naive.sql -c 8 -j 4 -T 15 | grep -E 'tps|transactions processed'
   ```
   After each run, count the accepted rows and the overlapping pairs:
   ```sql
   SELECT count(*) AS accepted FROM bookings_naive WHERE lower(during) >= '2026-01-01' + interval '5000 days';
   SELECT count(*) AS overlapping_pairs FROM bookings_naive a JOIN bookings_naive b ON a.room_id = b.room_id AND a.id < b.id AND a.during && b.during;
   ```
   For `excl` use `bookings` instead. Record, per method, calls per second (pgbench tps), accepted, rejected (`calls - accepted`) and overlapping pairs.
4. Under `READ COMMITTED` the naive method fails; try `SERIALIZABLE` for the naive function: wrap the call as `BEGIN ISOLATION LEVEL SERIALIZABLE; SELECT book_naive(...); COMMIT;` in the pgbench script (add `-D` and the explicit `BEGIN`/`END` lines). Failures appear as SQLSTATE `40001`; pgbench aborts the client on them unless you pass `--max-tries=20`. Record the retries (`pgbench` prints "number of retried transactions") and confirm zero overlapping pairs.
5. (Full path) Time a single booking insert and a conflicting one against the 5M-row GiST index; confirm that p99 insert latency stays sub-millisecond (the 5 ms sleep aside).

### What to measure

tps, accepted, overlapping pairs per method; error code seen; lock wait in task 2 (`SELECT wait_event_type, wait_event FROM pg_stat_activity` in a third session); GiST index size (`pg_relation_size('bookings_room_id_during_excl')`).

### Expected observations

* Task 1: both inserts succeed; the self-join returns one pair. Deterministic.
* Task 2: B blocks until A finishes; `wait_event_type = Lock`, `wait_event = transactionid`; error code `23P01`. Rollback in A lets B proceed. Deterministic.
* Task 3: `naive` produces many overlapping pairs (with 8 clients on 5 rooms and a 5 ms gap, a few percent to tens of percent of accepted rows are in an overlapping pair; hardware-dependent). `lock` and `excl` always produce 0. `lock` has the lowest tps because each room is a queue and the 5 ms sleep is inside the lock (expect tps near `rooms / 5 ms`, up to about 1,000/s with 5 rooms and enough clients, usually less); `excl` serializes only genuinely conflicting inserts: its accepted count is bounded by the number of non-overlapping slots (about 5 rooms x 60 days, so it saturates and then almost every call is rejected: that is correct behaviour, and your "accepted" number plateaus near the number of free slots).
* Task 4: zero overlapping pairs; retry count in the hundreds to thousands; tps lower than naive.

### Break it

Drop the `WHERE (status IN ('held','confirmed'))` predicate from the constraint (create a second table with an unconditional exclusion) and cancel a booking by setting `status = 'cancelled'`; try to re-book the window. It fails, which is why the predicate exists. Then try to put `hold_expires_at > now()` into the predicate: `ERROR: functions in index predicate must be marked IMMUTABLE`. Explain why (the predicate must give the same answer forever) and describe the sweeper job that replaces it.

### Reflection

1. In task 2, why does B block rather than fail immediately, and what does that say about throughput when many clients fight for the same room and window?
2. When would you choose "night inventory rows with a UNIQUE (room_id, night)" instead (lesson 11.6)? Name the product requirement that flips the choice.
3. Which of the three approaches continues to be correct if another service, a migration script and an admin in `psql` also write bookings?

### Cleanup

`DROP SCHEMA lab6 CASCADE;` (To rerun, `TRUNCATE bookings_naive` and delete post-history rows from `bookings`: `DELETE FROM bookings WHERE lower(during) >= '2026-01-01'::timestamptz + interval '5000 days';`.)

---

## Lab 7: Double-entry ledger with a deferred balance check

### Goal

Build the ledger of lesson 10.1, prove the invariant "every transaction sums to zero per currency" is enforced at commit, measure what the check costs, and show where the invariant is **not** enforced until you extend the trigger.

### Setup

```sql
CREATE SCHEMA lab7;
SET search_path = lab7, public;
\timing on
\set n_accounts 10000
-- With Lab 1 data you can use real owners: INSERT ... SELECT id FROM shop.users LIMIT :n_accounts. The pure-SQL form below works without it.

CREATE TABLE accounts (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, owner_id bigint,
  kind text NOT NULL CHECK (kind IN ('asset','liability','equity','revenue','expense')),
  currency char(3) NOT NULL, UNIQUE (id, currency));
CREATE TABLE ledger_transactions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, idempotency_key text NOT NULL UNIQUE,
  posted_at timestamptz NOT NULL DEFAULT now(), effective_date date NOT NULL,
  reverses_id bigint REFERENCES ledger_transactions(id));
CREATE TABLE ledger_entries (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, txn_id bigint NOT NULL REFERENCES ledger_transactions(id),
  account_id bigint NOT NULL, currency char(3) NOT NULL,
  amount_minor bigint NOT NULL CHECK (amount_minor <> 0),
  FOREIGN KEY (account_id, currency) REFERENCES accounts (id, currency));
CREATE INDEX ON ledger_entries (account_id, id);
CREATE INDEX ON ledger_entries (txn_id);

INSERT INTO accounts (owner_id, kind, currency) SELECT g, 'liability', 'USD' FROM generate_series(1, :n_accounts) g;
INSERT INTO accounts (owner_id, kind, currency) VALUES (NULL, 'revenue', 'USD'), (NULL, 'asset', 'EUR');   -- ids n+1 (fees, USD) and n+2 (EUR)

-- Invariant: sum(amount_minor) = 0 per (txn, currency), checked at commit. Covers INSERT, UPDATE and DELETE.
CREATE FUNCTION assert_balanced() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE t bigint := COALESCE(NEW.txn_id, OLD.txn_id);
BEGIN
  IF EXISTS (SELECT 1 FROM ledger_entries WHERE txn_id = t GROUP BY currency HAVING sum(amount_minor) <> 0) THEN
    RAISE EXCEPTION 'transaction % is unbalanced', t USING ERRCODE = '23514';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER entries_balanced AFTER INSERT ON ledger_entries
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION assert_balanced();   -- insert-only, as in the lesson: extended in "Break it"

CREATE FUNCTION post_transfer(p_key text, p_from bigint, p_to bigint, p_amt bigint, p_cur char(3)) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE t bigint;
BEGIN
  INSERT INTO ledger_transactions (idempotency_key, effective_date) VALUES (p_key, current_date)
    ON CONFLICT (idempotency_key) DO NOTHING RETURNING id INTO t;
  IF t IS NULL THEN RETURN NULL; END IF;                           -- replay: nothing posted
  INSERT INTO ledger_entries (txn_id, account_id, currency, amount_minor) VALUES (t, p_from, p_cur, -p_amt), (t, p_to, p_cur, p_amt);
  RETURN t;
END $$;
```

### Tasks

1. **Happy path and idempotency.** `SELECT post_transfer('k1', 1, 2, 500, 'USD');` returns an id; run it again with the same key: returns NULL and no new rows (`SELECT count(*) FROM ledger_entries`).
2. **Unbalanced rejected at commit, not at statement time.**
   ```sql
   BEGIN;
   INSERT INTO ledger_transactions (idempotency_key, effective_date) VALUES ('bad1', current_date);
   INSERT INTO ledger_entries (txn_id, account_id, currency, amount_minor)
     SELECT id, 1, 'USD', -100 FROM ledger_transactions WHERE idempotency_key = 'bad1';   -- accepted now: only one leg so far
   COMMIT;                                                                                -- ERROR 23514: transaction N is unbalanced
   ```
   Then post the two legs inside one transaction (balanced) and observe success.
3. **Currency safety.** Post a USD entry to the EUR account (id `n+2`): the composite FK rejects it with `23503`. Post a transfer with legs in two currencies that each sum to zero (4 legs, two per currency): accepted. Post one whose USD legs sum to zero but whose EUR legs do not: rejected.
4. **Throughput with and without the check.** 16 clients, 20 s, random accounts:
   ```sh
   pgfile led.sql <<'EOF'
   \set a random(1, 10000)
   \set b random(1, 10000)
   \set k random(1, 1000000000)
   SELECT lab7.post_transfer('pb-' || :k, :a, :b, 100, 'USD');
   EOF
   pgb -n -f /tmp/led.sql -c 16 -j 4 -T 20 | grep -E 'tps|latency average'
   pg -c "ALTER TABLE lab7.ledger_entries DISABLE TRIGGER entries_balanced;"
   pgb -n -f /tmp/led.sql -c 16 -j 4 -T 20 | grep -E 'tps|latency average'
   pg -c "ALTER TABLE lab7.ledger_entries ENABLE TRIGGER entries_balanced;"
   ```
   (Transfers with `a = b` post a debit and a credit to the same account; legal here.)
5. **Hot account.** Add a cached balance table updated inline, then send every transfer to the single fee account:
   ```sql
   CREATE TABLE account_balances (account_id bigint PRIMARY KEY, balance_minor bigint NOT NULL);
   INSERT INTO account_balances SELECT id, 0 FROM accounts;
   CREATE FUNCTION post_cached(p_key text, p_from bigint, p_to bigint, p_amt bigint) RETURNS bigint LANGUAGE plpgsql AS $$
   DECLARE t bigint := post_transfer(p_key, p_from, p_to, p_amt, 'USD');
   BEGIN
     IF t IS NOT NULL THEN
       UPDATE account_balances SET balance_minor = balance_minor - p_amt WHERE account_id = p_from;
       UPDATE account_balances SET balance_minor = balance_minor + p_amt WHERE account_id = p_to;
     END IF; RETURN t; END $$;
   ```
   Benchmark `post_cached` with `p_to` random (spread) versus `p_to = 10001` (the fee account, hot) with 16 clients for 20 s. Deadlocks are possible when two transactions lock the same pair in opposite order; observe the `deadlock detected` count in the log (`docker compose -f infra/compose/postgres.yml logs postgres | grep -c deadlock`) and fix by updating the lower account id first.
6. **Reconcile.** The global invariant and the cache invariant:
   ```sql
   SELECT currency, sum(amount_minor) FROM ledger_entries GROUP BY currency;                       -- must be 0
   SELECT count(*) FROM account_balances b JOIN (SELECT account_id, sum(amount_minor) s FROM ledger_entries GROUP BY 1) e USING (account_id) WHERE b.balance_minor <> e.s;   -- must be 0 if all posts used post_cached
   ```
7. **Immutability by privilege.**
   ```sql
   CREATE ROLE ledger_app NOLOGIN;
   GRANT USAGE ON SCHEMA lab7 TO ledger_app;
   GRANT SELECT, INSERT ON ledger_entries, ledger_transactions TO ledger_app;
   GRANT SELECT ON accounts TO ledger_app;
   GRANT USAGE ON ALL SEQUENCES IN SCHEMA lab7 TO ledger_app;
   SET ROLE ledger_app;
   UPDATE ledger_entries SET amount_minor = 1 WHERE id = 1;     -- ERROR: permission denied
   DELETE FROM ledger_entries WHERE id = 1;                      -- ERROR: permission denied
   RESET ROLE;
   ```

### What to measure

tps and latency with the trigger enabled versus disabled; tps with spread versus hot account; deadlock count; the reconciliation counts.

### Expected observations (hardware-dependent)

* Task 2 and 3: deterministic errors `23514` at `COMMIT` and `23503`.
* Task 4: with the check on, tps is 60 to 90% of the tps with it off (an extra index lookup of 2 rows and a group-by per entry; the per-row deferred trigger fires twice per transfer). The cost grows quadratically with legs per transaction: a 100-leg transaction fires the trigger 100 times, each aggregating up to 100 entries. Try it: post one 100-leg transaction and time it versus 100 two-leg ones.
* Task 5: spread accounts about 3,000 to 12,000 tps on 16 clients (commit-bound); hot fee account collapses toward `1 / commit time` (200 to 2,000 tps), with latency growing linearly with the number of clients. Fixes from the lesson: derive the hot balance by summation, shard the account, or batch.
* Task 7: both statements fail.

### Break it

The trigger as written only fires on INSERT. As a superuser, corrupt the ledger and watch nothing complain:
```sql
UPDATE ledger_entries SET amount_minor = amount_minor + 1 WHERE id = (SELECT min(id) FROM ledger_entries);
SELECT currency, sum(amount_minor) FROM ledger_entries GROUP BY 1;          -- no longer 0, and no error was raised
```
Fix it by extending the trigger: `DROP TRIGGER entries_balanced ON ledger_entries; CREATE CONSTRAINT TRIGGER entries_balanced AFTER INSERT OR UPDATE OR DELETE ON ledger_entries DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION assert_balanced();` (the function already handles `OLD`), then repeat the unbalancing `UPDATE` inside a transaction and see `23514` at commit. Note the lesson: privileges (task 7) stop the application role, the trigger stops a mistaken superuser script, and the reconciliation query in task 6 catches everything else (`ALTER TABLE ... DISABLE TRIGGER`, restored backups, bulk loads with `session_replication_role = replica`).

### Reflection

1. Why is the balance check deferred, and what would break if it ran after each statement?
2. The cache `account_balances` and the entries can disagree. List three causes and say which mechanism from lesson 5.3 detects each.
3. Why is the idempotency key unique on `ledger_transactions` rather than on `ledger_entries`, and why would a global (not per-merchant) key be a problem in a multi-tenant processor?

### Cleanup

`DROP SCHEMA lab7 CASCADE; DROP ROLE ledger_app;`

---

## Lab 8: Multi-tenant row-level security

### Goal

Implement shared-table multi-tenancy with composite foreign keys and RLS, measure the policy overhead, break it three ways (owner bypass, leaked session setting, cross-tenant FK), and compare with schema-per-tenant catalog growth.

### Setup

Tenants are derived from orders when Lab 1 data is present (`tenant = 1 + user_id % 1000`, so the skewed users give skewed tenants); the SQL fallback generates a Zipf-like distribution directly.

```sql
CREATE SCHEMA saas;
SET search_path = saas, public;
\timing on
\set n_tasks 1000000
-- full path: \set n_tasks 20000000

CREATE TABLE tenants (id bigint PRIMARY KEY, slug text NOT NULL UNIQUE);
INSERT INTO tenants SELECT g, 'tenant' || g FROM generate_series(1, 1000) g;

CREATE TABLE projects (
  tenant_id bigint NOT NULL REFERENCES tenants(id), id bigint NOT NULL, name text NOT NULL,
  PRIMARY KEY (tenant_id, id));
INSERT INTO projects SELECT t.id, p, 'project' || p FROM tenants t, generate_series(1, 20) p;

CREATE TABLE tasks (
  tenant_id bigint NOT NULL, id bigint NOT NULL, project_id bigint NOT NULL, title text NOT NULL,
  done boolean NOT NULL DEFAULT false, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, id),
  FOREIGN KEY (tenant_id, project_id) REFERENCES projects (tenant_id, id));       -- tenant is part of the key

-- Option A (Lab 1 data present): tenant = 1 + user_id % 1000 from shop.orders (skew inherited from the generator).
-- INSERT INTO tasks SELECT 1 + o.user_id % 1000, o.id, 1 + o.id % 20, 'task ' || o.id, o.status = 'delivered', o.created_at FROM shop.orders o LIMIT :n_tasks;
-- Option B (pure SQL): quadratic skew over 1000 tenants.
INSERT INTO tasks
SELECT t.tenant_id, row_number() OVER (PARTITION BY t.tenant_id), 1 + (g % 20), 'task ' || g, g % 3 = 0, now() - (g % 1000) * interval '1 hour'
FROM (SELECT g, 1 + floor(1000 * random() ^ 2)::bigint AS tenant_id FROM generate_series(1, :n_tasks) g) t;
ANALYZE;
SELECT count(*), max(c) AS biggest_tenant, min(c) AS smallest FROM (SELECT count(*) c FROM tasks GROUP BY tenant_id) s;

CREATE ROLE tenant_app NOLOGIN;
GRANT USAGE ON SCHEMA saas TO tenant_app;
GRANT SELECT, INSERT, UPDATE, DELETE ON tasks, projects TO tenant_app;
GRANT SELECT ON tenants TO tenant_app;
```

RLS (fail closed: an unset setting yields NULL and matches nothing):

```sql
ALTER TABLE tasks ENABLE ROW LEVEL SECURITY;
ALTER TABLE tasks FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tasks
  USING      (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::bigint)
  WITH CHECK (tenant_id = NULLIF(current_setting('app.tenant_id', true), '')::bigint);
```

### Tasks

1. **Isolation works.**
   ```sql
   SET ROLE tenant_app;
   SELECT count(*) FROM tasks;                          -- 0: no tenant set, fails closed
   BEGIN; SET LOCAL app.tenant_id = '7'; SELECT count(*), min(tenant_id), max(tenant_id) FROM tasks; COMMIT;   -- only tenant 7
   BEGIN; SET LOCAL app.tenant_id = '7';
   INSERT INTO tasks (tenant_id, id, project_id, title) VALUES (8, 1, 1, 'x');   -- ERROR: new row violates row-level security policy
   ROLLBACK;
   RESET ROLE;
   ```
2. **Planner view.** `EXPLAIN (ANALYZE, BUFFERS)` the same query, once as superuser (RLS bypassed) and once as `tenant_app` with `app.tenant_id` set:
   ```sql
   EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM tasks WHERE tenant_id = 7 AND done;
   SET ROLE tenant_app; BEGIN; SET LOCAL app.tenant_id = '7';
   EXPLAIN (ANALYZE, BUFFERS) SELECT count(*) FROM tasks WHERE done;       -- no explicit predicate: the policy supplies it
   COMMIT; RESET ROLE;
   ```
   Both should use the `(tenant_id, id)` primary-key index on the leading column. Record the plan and time. Then try the same with a **missing index**: how does it look if the table were keyed `(id)` only? (Create `tasks_noidx AS TABLE tasks` without keys and repeat.)
3. **Overhead under load.** `pgbench` with a per-transaction `SET LOCAL`, as a pooled application would do, versus a plain tenant-filtered query as superuser. (`-U` the role: use a login role; `CREATE ROLE tenant_login LOGIN PASSWORD 'x' IN ROLE tenant_app;`, then `pgb -U tenant_login`.)
   ```sh
   pg -c "CREATE ROLE tenant_login LOGIN PASSWORD 'x' IN ROLE tenant_app"
   pgfile rls.sql <<'EOF'
   \set t random(1, 1000)
   BEGIN;
   SELECT set_config('app.tenant_id', :t::text, true);
   SELECT count(*) FROM saas.tasks WHERE done AND created_at > now() - interval '7 days';
   END;
   EOF
   pgfile nrls.sql <<'EOF'
   \set t random(1, 1000)
   SELECT count(*) FROM saas.tasks WHERE tenant_id = :t AND done AND created_at > now() - interval '7 days';
   EOF
   PGPASSWORD=x docker compose -f infra/compose/postgres.yml exec -T -e PGPASSWORD=x postgres pgbench -h localhost -U tenant_login -d app -n -f /tmp/rls.sql -c 16 -j 4 -T 20
   pgb -n -f /tmp/nrls.sql -c 16 -j 4 -T 20
   ```
4. **Schema per tenant, catalog growth.** Create 300 schemas with 10 tables and 2 indexes each and watch the catalog and DDL times:
   ```sql
   SELECT count(*) AS relations_before FROM pg_class;
   \timing on
   DO $$ BEGIN FOR i IN 1..300 LOOP
     EXECUTE format('CREATE SCHEMA tn_%s', i);
     FOR j IN 1..10 LOOP EXECUTE format('CREATE TABLE tn_%s.t%s (id bigint PRIMARY KEY, a text, b int)', i, j); END LOOP;
   END LOOP; END $$;
   SELECT count(*) AS relations_after FROM pg_class;
   SELECT pg_size_pretty(pg_total_relation_size('pg_catalog.pg_class') + pg_total_relation_size('pg_catalog.pg_attribute')) AS catalog_size;
   -- one "migration" on every tenant (what ALTER across schemas costs):
   DO $$ DECLARE s text; BEGIN FOR s IN SELECT nspname FROM pg_namespace WHERE nspname LIKE 'tn\_%' LOOP
     EXECUTE format('ALTER TABLE %I.t1 ADD COLUMN c int', s); END LOOP; END $$;
   ```
   Extrapolate to 10,000 tenants x 50 tables (lesson 9.5): relations = 10,000 x 50 x 2 (heap + PK index) = 1,000,000, plus TOAST and sequences.

### What to measure

tps and latency for RLS versus explicit predicate; plan shapes; creation time of 3,000 tables; `pg_class` row count growth; time of the per-schema migration loop.

### Expected observations

* Task 1: deterministic (0 rows without tenant; one tenant's rows; policy violation on cross-tenant insert).
* Task 2: the policy appears as a plain filter (`Filter: (tenant_id = NULLIF(current_setting(...)))`; Postgres evaluates `current_setting` once as a stable expression, so it becomes an index condition on the PK; same plan as the explicit query in most cases, same buffers). Without the leading `tenant_id` key the policy forces a sequential scan of the entire table: the "RLS is slow" folklore is mostly a missing-index problem.
* Task 3: RLS path 70 to 100% of the explicit-predicate tps (the extra `BEGIN`, `set_config` and `END` round trips are the larger cost; hardware-dependent). Each tenant's query touches about 1/1000 of the table on average, but your skew makes the biggest tenants 20x to 100x the median: look at `latency stddev`.
* Task 4: about 3,000 tables and 3,000 PK indexes created in 10 to 60 s; `pg_class` grows by about 6,000 rows (plus sequences/toast: about 9,000 with TOAST tables); the migration loop touches 300 tables in well under a few seconds, but at 10,000 tenants it is 10,000 `ALTER`s each needing `ACCESS EXCLUSIVE` on its own table: a scripting and retry problem, not a CPU one. `pg_dump` time and autovacuum worker scheduling are the next casualties (not measured here).

### Break it

Three leaks, in order:

1. **Owner bypass.** Disable `FORCE` and query as the table owner (`app`, a superuser here: superusers bypass RLS regardless; create a non-superuser owner to see the `FORCE` effect: `CREATE ROLE owner_r LOGIN; ALTER TABLE tasks OWNER TO owner_r; ALTER TABLE tasks NO FORCE ROW LEVEL SECURITY;` then `SET ROLE owner_r; SELECT count(*) FROM tasks;` returns everything; re-enable `FORCE` and repeat).
2. **Session-level leak in a pooled connection.** Simulate a pool: `SET ROLE tenant_app; SET app.tenant_id = '7';` (session level, no `LOCAL`), `RESET ROLE`'s sibling: now "another client" borrows the same connection and runs `SELECT count(*) FROM tasks;` and sees tenant 7's rows without setting anything. Fix: `SET LOCAL` inside a transaction (or `RESET ALL` in the pool's reset query: `DISCARD ALL`).
3. **Cross-tenant FK.** Temporarily drop the composite FK and replace it with `FOREIGN KEY (project_id) REFERENCES projects(id)` (which requires `projects.id` unique: add `UNIQUE (id)`). Insert a task for tenant 7 pointing at tenant 8's project: accepted. Restore the composite FK and repeat: rejected with `23503`. RLS alone does not prevent this.

### Reflection

1. Which of the three leaks would a code review plus integration tests have caught, and which only an adversarial test with two tenants would?
2. Your biggest tenant is 100x the median. What does the shared-table model do to their experience, and what is the escape hatch (hint: move one tenant to its own shard or schema; what has to be true of the keys for that to be easy)?
3. State the break-even: at what tenant count and per-tenant table count does schema-per-tenant stop being operable on one cluster, given your task 4 numbers?

### Cleanup

```sql
DROP SCHEMA saas CASCADE;
DO $$ DECLARE s text; BEGIN FOR s IN SELECT nspname FROM pg_namespace WHERE nspname LIKE 'tn\_%' LOOP EXECUTE format('DROP SCHEMA %I CASCADE', s); END LOOP; END $$;
DROP ROLE IF EXISTS tenant_login; DROP ROLE IF EXISTS tenant_app; DROP ROLE IF EXISTS owner_r;
```

---

## Lab 9: Expand and contract with a backfill under concurrent writes

### Goal

Replace `orders.status text` with `orders.status_id smallint` (a lookup table) on a live table while `pgbench` hammers it, with no failed writes and bounded latency. Compare to the naive one-shot migration. Measure p99 write latency and lock waits per phase.

### Setup

Work on a copy so the base data stays intact (copy time is part of the lab; the full path copies 20M rows, so give it a few minutes):

```sql
CREATE SCHEMA mig;
SET search_path = mig, public;
\timing on
CREATE TABLE orders (LIKE shop.orders INCLUDING ALL);
INSERT INTO orders SELECT * FROM shop.orders;
CREATE SEQUENCE ord_seq;
SELECT setval('ord_seq', (SELECT max(id) FROM orders) + 1000);
ANALYZE orders;
```
If you skipped Lab 1: `CREATE TABLE mig.orders (id bigint PRIMARY KEY, user_id bigint NOT NULL, status text NOT NULL, total_cents bigint NOT NULL, currency char(3) NOT NULL, created_at timestamptz NOT NULL);` and fill it with the Lab 1 SQL fallback adapted to the `mig` schema.

The live write workload: 70% inserts of new orders, 30% status changes of random existing orders. Keep it running in a second terminal in each phase (30 to 60 s is enough per phase) with a per-transaction log for latencies:

```sh
pgfile mig_load.sql <<'EOF'
\set r random(1, 100)
\set uid random(1, 100000)
\set maxid 1000000
\set oid random(1, :maxid)
SELECT nextval('mig.ord_seq') AS nid \gset
\if :r <= 70
INSERT INTO mig.orders VALUES (:nid, :uid, 'pending', 4200, 'USD', now());
\else
UPDATE mig.orders SET status = 'paid' WHERE id = :oid;
\endif
EOF
# set maxid to your quick/full orders count (1000000 or 20000000): pgbench -D maxid=... is not substituted inside \set, so edit the file.
phase() { pgb -n -f /tmp/mig_load.sql -c 8 -j 4 -T "${1:-45}" -L 50 --log --log-prefix=/tmp/phase_$2 ; }
p99() { docker compose -f infra/compose/postgres.yml exec -T postgres sh -c "cat /tmp/phase_$1.* | awk '{print \$3}' | sort -n | awk '{a[NR]=\$1} END {print \"n=\" NR \" p50_us=\" a[int(NR*0.5)] \" p99_us=\" a[int(NR*0.99)] \" max_us=\" a[NR]}'"; }
```
(`p99` computes percentiles from the third column, the latency in microseconds, of pgbench's per-transaction log. With `sdm` you may instead extract the column and run `sdm util histogram -`.)

Baseline first: `phase 45 base; p99 base`.

### Tasks (each step run with the load active)

1. **Expand.** Lookup table, nullable column, and the dual-write trigger (stands in for "application v2 writes both"):
   ```sql
   SET lock_timeout = '2s';
   CREATE TABLE status_lookup (id smallint PRIMARY KEY, name text NOT NULL UNIQUE);
   INSERT INTO status_lookup VALUES (1,'pending'),(2,'paid'),(3,'shipped'),(4,'delivered'),(5,'cancelled'),(6,'refunded');
   ALTER TABLE orders ADD COLUMN status_id smallint;                        -- metadata-only
   CREATE FUNCTION orders_dual_write() RETURNS trigger LANGUAGE plpgsql AS $$
   BEGIN NEW.status_id := (SELECT id FROM mig.status_lookup WHERE name = NEW.status); RETURN NEW; END $$;
   CREATE TRIGGER orders_dual BEFORE INSERT OR UPDATE OF status ON orders FOR EACH ROW EXECUTE FUNCTION orders_dual_write();
   ```
   Run `phase 45 expand; p99 expand`. The dual-write trigger costs one index lookup per write.
2. **Backfill in batches** (the idempotent, resumable procedure; it commits per batch and sleeps between batches to bound replica lag and vacuum pressure):
   ```sql
   CREATE PROCEDURE backfill_status(batch int DEFAULT 10000, pause numeric DEFAULT 0.05) LANGUAGE plpgsql AS $$
   DECLARE lo bigint; hi bigint; n int; total bigint := 0;
   BEGIN
     SELECT min(id) INTO lo FROM mig.orders WHERE status_id IS NULL;
     WHILE lo IS NOT NULL LOOP
       UPDATE mig.orders o SET status_id = l.id FROM mig.status_lookup l
        WHERE o.status = l.name AND o.status_id IS NULL AND o.id >= lo AND o.id < lo + batch;
       GET DIAGNOSTICS n = ROW_COUNT; total := total + n;
       COMMIT;
       PERFORM pg_sleep(pause);
       SELECT min(id) INTO lo FROM mig.orders WHERE status_id IS NULL AND id >= lo + batch;
     END LOOP;
     RAISE NOTICE 'backfilled % rows', total;
   END $$;
   ```
   Start `phase 120 backfill` in a terminal and `CALL backfill_status(10000, 0.05);` in `pgi` at the same time. Record the backfill duration, the p99 during it, and `SELECT n_dead_tup, last_autovacuum FROM pg_stat_user_tables WHERE relname = 'orders';` afterward.
3. **Verify.** `SELECT count(*) FROM orders WHERE status_id IS NULL;` must be 0 (concurrent inserts are covered by the trigger). Then the semantic check: `SELECT count(*) FROM orders o JOIN status_lookup l ON l.id = o.status_id WHERE l.name <> o.status;` must be 0.
4. **Constrain without long locks.**
   ```sql
   SET lock_timeout = '2s';
   ALTER TABLE orders ADD CONSTRAINT orders_status_id_nn CHECK (status_id IS NOT NULL) NOT VALID;
   ALTER TABLE orders VALIDATE CONSTRAINT orders_status_id_nn;                         -- SHARE UPDATE EXCLUSIVE: writes continue
   ALTER TABLE orders ADD CONSTRAINT orders_status_fk FOREIGN KEY (status_id) REFERENCES status_lookup(id) NOT VALID;
   ALTER TABLE orders VALIDATE CONSTRAINT orders_status_fk;
   ALTER TABLE orders ALTER COLUMN status_id SET NOT NULL;                             -- uses the validated check: no scan
   ALTER TABLE orders DROP CONSTRAINT orders_status_id_nn;
   CREATE INDEX CONCURRENTLY orders_status_id_idx ON orders (status_id);               -- outside a transaction
   ```
   Run `phase 60 constrain; p99 constrain` while this executes in `pgi` (the commands are quick; start the load first, then paste).
5. **Switch reads and contract.** Reads of `status` become reads of `status_id` (`SELECT count(*) FROM orders WHERE status_id = 2;` instead of `status = 'paid'`; confirm the index is used). Then stop writing the old column: drop the trigger and column once your "v4" is deployed:
   ```sql
   ALTER TABLE orders ALTER COLUMN status DROP NOT NULL;                     -- v3 stops needing it; old code is gone
   DROP TRIGGER orders_dual ON orders;
   ALTER TABLE orders DROP COLUMN status;
   ```
   (The load script still writes `status`: update it to write `status_id` first, or it errors; that is the reason for sequencing the app deploys before the contract step. Edit `/tmp/mig_load.sql` accordingly and rerun the phase to confirm zero errors.)
6. **Naive migration for contrast** (do this on a second copy, `mig.orders2`, with the load pointing at it): in one transaction, `ALTER TABLE ... ADD COLUMN status_id smallint; UPDATE orders2 SET status_id = (SELECT id FROM status_lookup WHERE name = status); ALTER TABLE ... SET NOT NULL; CREATE INDEX ...` (non-concurrent). Record pgbench's max latency and the number of seconds with zero tps (`-P 1` prints per-second tps), the table size afterward (`pg_total_relation_size`, expect about 2x until vacuum), and WAL written.

### What to measure

p50/p99/max write latency per phase; tps per phase; backfill wall time and rows/s; `pg_stat_activity` lock waits (`wait_event_type = 'Lock'`) during the DDL steps; table size and dead tuples after the backfill; WAL bytes for backfill versus naive.

### Expected observations

* Baseline: 8 clients on small single-row writes: 3,000 to 15,000 tps, p99 0.5 to 5 ms (hardware-dependent, commit-bound).
* Expand: the `ALTER TABLE ADD COLUMN` itself takes under 50 ms; p99 moves by at most a few tenths of a millisecond from the trigger lookup.
* Backfill with 10,000-row batches and 50 ms pauses: about 20,000 to 150,000 rows/s of backfill throughput on the quick path (1M rows: 10 to 60 s); write p99 within 1.5x to 3x of baseline; zero failed transactions. The table grows by about the size of the updated tuples (dead versions) until autovacuum reclaims them: expect 1.2x to 1.9x heap size right after, because the backfill rewrites every row once.
* `VALIDATE CONSTRAINT` runs concurrently with writes (a scan of 1M rows: 0.1 to 1 s); `SET NOT NULL` is near-instant afterward; `CREATE INDEX CONCURRENTLY` takes 2x to 3x as long as a plain build but never blocks writes (p99 may rise by 1.2x to 3x).
* Naive: during the single-statement `UPDATE` of every row the writes that touch rows being updated wait on row locks; and the non-concurrent `CREATE INDEX` blocks all writes for its full duration (seconds on 1M rows, minutes on 20M). Expect max latency in the seconds, a stretch of zero tps, table size about 2x, and WAL 2x to 4x the backfill's (index and full-page writes included). At 20M rows the stall becomes minutes: that is the point.

### Break it

Reproduce lock queueing: in session A, `BEGIN; SELECT count(*) FROM mig.orders;` (an open transaction holding `ACCESS SHARE`); in session B (load running) `ALTER TABLE mig.orders ADD COLUMN junk int;` waits for `ACCESS EXCLUSIVE`; the load immediately stalls, because every new statement queues behind B. Check `SELECT pid, wait_event_type, wait_event, state, left(query, 50) FROM pg_stat_activity WHERE datname = 'app';`. Then `COMMIT` in A and watch the pile-up drain. Repeat with `SET lock_timeout = '2s'` in session B: the ALTER fails after 2 s and the load recovers; the retry-with-backoff pattern is the production remedy.

### Reflection

1. At which of the seven phases of lesson 12.2 is rollback still free? What does the contract step cost you?
2. Your backfill used a pause of 50 ms. If replicas lagged 10 s behind, which knob would you change, and how would you detect the lag (`pg_stat_replication.replay_lag`)?
3. Why does the backfill `UPDATE` check `status_id IS NULL` in its `WHERE`, and what does that buy when the job is killed and restarted?

### Cleanup

`DROP SCHEMA mig CASCADE;`

---

## Lab 10: Star schema rollup versus the OLTP query

### Goal

Build a star schema (grain: one row per order line) with a Type 2 customer dimension from the `shop` tables, and compare an analytic query on the OLTP shape, the star, and a pre-aggregated rollup. Verify that Type 2 gives correct history and Type 1 does not.

### Setup

Requires Lab 1 (`shop.*`). Query: **monthly revenue by product category and customer country**.

```sql
CREATE SCHEMA dw;
SET search_path = dw, shop, public;
\timing on

CREATE TABLE dim_date AS
SELECT to_char(d, 'YYYYMMDD')::int AS date_key, d::date AS day, date_trunc('month', d)::date AS month, extract(year FROM d)::int AS year, extract(dow FROM d)::int AS dow
FROM generate_series('2019-12-01'::date, '2026-12-31', interval '1 day') d;
ALTER TABLE dim_date ADD PRIMARY KEY (date_key);

CREATE TABLE dim_product AS SELECT id AS product_key, id AS product_id, sku, title, category FROM shop.products;
ALTER TABLE dim_product ADD PRIMARY KEY (product_key);

-- Type 2: new surrogate key per version; the first version of each user is valid from -infinity.
CREATE TABLE dim_customer (
  customer_sk bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, customer_id bigint NOT NULL,
  country char(2) NOT NULL, plan text NOT NULL, valid_from timestamptz NOT NULL, valid_to timestamptz NOT NULL DEFAULT 'infinity');
INSERT INTO dim_customer (customer_id, country, plan, valid_from) SELECT id, country, plan, '-infinity' FROM shop.users;
CREATE UNIQUE INDEX ON dim_customer (customer_id) WHERE valid_to = 'infinity';
CREATE INDEX ON dim_customer (customer_id, valid_from);
-- Simulate 2% of customers relocating on 2024-07-01: close version 1, add version 2.
CREATE TEMP TABLE movers AS SELECT customer_id FROM dim_customer WHERE customer_id % 50 = 0;
UPDATE dim_customer c SET valid_to = '2024-07-01' FROM movers m WHERE c.customer_id = m.customer_id AND c.valid_to = 'infinity';
INSERT INTO dim_customer (customer_id, country, plan, valid_from)
SELECT c.customer_id, CASE c.country WHEN 'US' THEN 'CA' ELSE 'US' END, c.plan, '2024-07-01' FROM dim_customer c JOIN movers m USING (customer_id) WHERE c.valid_to = '2024-07-01';
ANALYZE dim_customer;

-- Fact at the declared grain: one row per order line. Narrow, integer keys. (-1 sk is not needed here: no orphans after Lab 1 FKs.)
CREATE TABLE fact_order_line AS
SELECT d.date_key, c.customer_sk, i.product_id AS product_key, o.id AS order_id, i.line_no,
       i.quantity::int AS quantity, (i.quantity * i.unit_price_cents)::bigint AS revenue_cents
FROM shop.orders o
JOIN shop.order_items i ON i.order_id = o.id
JOIN dim_date d ON d.date_key = to_char(o.created_at AT TIME ZONE 'UTC', 'YYYYMMDD')::int
JOIN dim_customer c ON c.customer_id = o.user_id AND o.created_at >= c.valid_from AND o.created_at < c.valid_to
WHERE o.status NOT IN ('cancelled','refunded');
ALTER TABLE fact_order_line ADD PRIMARY KEY (order_id, line_no);
CREATE INDEX ON fact_order_line (date_key);
ANALYZE fact_order_line;
SELECT count(*) FROM fact_order_line;
SELECT pg_size_pretty(pg_total_relation_size('fact_order_line')) fact, pg_size_pretty(pg_total_relation_size('shop.orders') + pg_total_relation_size('shop.order_items')) oltp;
```

(If the fact count is lower than `order_items` rows with eligible statuses, a join dropped rows: find out which dimension has a gap. This is the "unknown member" problem of lesson 13. If the `dim_date` range does not cover your orders' dates, widen `generate_series`.)

The same question, three ways:

```sql
-- OLTP shape
EXPLAIN (ANALYZE, BUFFERS)
SELECT date_trunc('month', o.created_at)::date AS month, p.category, u.country, sum(i.quantity * i.unit_price_cents) AS revenue_cents
FROM shop.orders o JOIN shop.order_items i ON i.order_id = o.id JOIN shop.products p ON p.id = i.product_id JOIN shop.users u ON u.id = o.user_id
WHERE o.status NOT IN ('cancelled','refunded') AND o.created_at >= '2025-01-01' AND o.created_at < '2026-01-01'
GROUP BY 1, 2, 3;

-- Star
EXPLAIN (ANALYZE, BUFFERS)
SELECT d.month, p.category, c.country, sum(f.revenue_cents) AS revenue_cents
FROM fact_order_line f JOIN dim_date d USING (date_key) JOIN dim_product p USING (product_key) JOIN dim_customer c USING (customer_sk)
WHERE d.year = 2025 GROUP BY 1, 2, 3;

-- Rollup (grain: month x category x country)
CREATE TABLE rollup_mcc AS
SELECT d.month, p.category, c.country, sum(f.revenue_cents) AS revenue_cents, sum(f.quantity) AS units, count(*) AS lines
FROM fact_order_line f JOIN dim_date d USING (date_key) JOIN dim_product p USING (product_key) JOIN dim_customer c USING (customer_sk)
GROUP BY 1, 2, 3;
ALTER TABLE rollup_mcc ADD PRIMARY KEY (month, category, country);
ANALYZE rollup_mcc;
EXPLAIN (ANALYZE, BUFFERS) SELECT month, category, country, revenue_cents FROM rollup_mcc WHERE month >= '2025-01-01' AND month < '2026-01-01';
```

### Tasks

1. Build everything; record build times and sizes. Check the fact grain: `SELECT count(*) = count(DISTINCT (order_id, line_no)) FROM fact_order_line;` must be true.
2. Run the three queries three times each; record time, buffers, plan.
3. Verify equality: the OLTP shape groups by the customer's **current** country, the star by the country **at order time**. Compare totals by country for the 2% movers:
   ```sql
   SELECT country, sum(revenue_cents) FROM rollup_mcc WHERE month >= '2025-01-01' AND month < '2026-01-01' GROUP BY 1 ORDER BY 1;
   ```
   and the same from the OLTP query with a `GROUP BY u.country`. Totals per country differ exactly by the movers' post-July-2024 orders: show it. (The Type 1 behaviour re-attributes history; the Type 2 star attributes each order to the country the customer lived in then.)
4. Incremental refresh of the rollup for one month: `DELETE FROM rollup_mcc WHERE month = '2025-06-01'; INSERT ... SELECT ... WHERE d.month = '2025-06-01' ...;` in one transaction; time it. Contrast with `CREATE MATERIALIZED VIEW` plus `REFRESH MATERIALIZED VIEW CONCURRENTLY` (needs a unique index): time both; note that `CONCURRENTLY` recomputes everything.
5. Add late-arriving data: insert one order dated 2025-03-04 after the rollup was built; observe that the rollup is now wrong until refreshed, and write down the watermark policy that would make this acceptable.

### What to measure

Build times; fact versus OLTP size; query times and buffers for the three shapes; refresh times; difference in country totals.

### Expected observations (hardware-dependent times, structural ratios)

* The fact table is narrower than `orders` joined with `order_items`: about 50 to 55 B per row (five or six fixed-width columns, no text) versus the 60 to 80 B of the two OLTP rows combined; expect `fact_order_line` total (with PK and one index) of 0.9x to 1.5x of the OLTP pair at the same row count (indexes dominate). On a row store the star is **not** dramatically smaller; the big win is on a column store, which is a conclusion to write down.
* OLTP shape versus star for one year of data (one sixth of rows, 500k orders, 1.5M lines on quick path): 400 ms to 3 s versus 300 ms to 2 s. Expect only a 1x to 2x difference: the planner does the same hash-joins and aggregation either way; the star saves the join through `orders` (one fewer join) and reads narrow integer rows. Record this honestly; the point is that the star's value comes from the pipeline and the dimensions' history, not from row-store speed.
* Rollup: 0.2 to 3 ms (a few thousand rows: 12 months x 50 categories x 10 countries is 6,000); 100x to 5,000x faster than the star and OLTP shapes. The rollup costs a refresh job and a lag.
* Country totals differ for the 2% movers for orders dated after 2024-07-01, in the quantity of their revenue (about 2% x (1.5 / 6 of the data after July 2024 ... roughly 20 to 25% of orders)), i.e. roughly 0.4% to 0.5% of revenue moves between countries.
* Materialized view refresh concurrently takes as long as a full rebuild (seconds to a minute on quick path); the single-month rebuild takes about 1/72 of that.

### Break it

Switch the dimension to Type 1 (overwrite): `UPDATE dim_customer SET country = ... WHERE ...` for the movers with no versioning, rebuild the rollup, and show that January 2024 revenue changed after the fact: a closed month moved. State which stakeholder would notice first (finance) and why Type 2 exists. Then delete a dimension row that the fact table references (`DELETE FROM dim_product WHERE product_key = 7;`): with no FK declared on the fact table (typical in warehouses for load speed), the delete succeeds and the fact rows become orphans; count them with an anti-join. Explain what the pipeline does instead (unknown-member row `-1`, checks after load).

### Reflection

1. Declare the grain of `fact_order_line` in one sentence. What goes wrong if someone adds `order_total_cents` as a measure on it?
2. When is the rollup better than a materialized view, and when is it worse (hint: partial refresh, late data, ownership)?
3. At what row count would you move this to a column store, and which of your measured numbers would you cite?

### Cleanup

`DROP SCHEMA dw CASCADE;`. To remove everything from the module: `docker compose -f infra/compose/postgres.yml down -v`.

---

## Tool requests

None. All labs use only flags listed in `tools/CONTRACT.md` (`sdm gen users|products|orders|order-items` with `--count`, `--seed`, `--no-header`, `--users`, `--user-skew`, `--orders`, `--products`, `--items-per-order`, `--product-skew`, `--categories`, and `sdm util histogram`). `sdm gen tree --nodes N --fanout F` (columns `id,parent_id,name,depth`; csv/sql) now exists and can replace the SQL construction in Lab 4.
