# Module 03 project: Design, load and defend a 10M-order marketplace schema

One multi-session project (about 12 to 20 hours over a week). You take a written business scenario and produce: a conceptual and a logical ERD, a physical PostgreSQL 16 schema, an index plan justified by access patterns, a 10M+ order dataset, a benchmark report against fixed latency budgets, a written trade-off review, rehearsed migrations for three requirement changes, and a design document. It is graded by a rubric (section 14) and by shell scripts you run yourself (section 11).

Everything is specified by observable behavior: SQL, `psql`, `pgbench`, shell and `sdm`. You may write any helper code in any language; the required artifacts are SQL and shell.

Prerequisites: lesson `README.md` sections 3 to 12, and Labs 1, 2 and 9 (base tables, normalized versus denormalized, expand and contract). Lab 1 defines the base tables you extend here. This project keeps its table and column names (`users`, `products`, `orders`, `order_items`, and the columns listed in Lab 1) but deliberately changes physical details: identity keys, column order, constraints. Those changes are part of the grading.

---

## 1. Scenario

Northwind Market (fictional) is a consumer marketplace. Today it runs on a prototype schema (the four Lab 1 tables, no foreign keys, no history). Over six years it has accumulated roughly 1 million users, 100 thousand products and 10 million orders, and the team is about to rebuild the order system. Problems with the prototype that the new schema must fix:

* Support found duplicate accounts that differ only in e-mail case.
* An order's total sometimes disagrees with its lines, and nobody can say which is right.
* A product price change rewrote the apparent history of old orders in a BI report (the report joined to the current price).
* Orders move through states (`pending`, `paid`, `shipped`, `delivered`, `cancelled`, `refunded`) with no record of who moved them or when, and illegal jumps (`delivered` back to `pending`) have happened.
* "My orders" pages are slow for heavy buyers, and the ops "oldest pending orders" screen times out.
* Payments are not modeled at all: one order can have a failed card attempt and a successful retry, and finance cannot reconcile.

You are the database designer. You do not build the application; you deliver a schema that the application team can rely on, evidence that it meets its budgets at scale, and a plan for the changes the business already knows are coming (section 10).

## 2. Requirements

Numbering is stable; your tests, ERD annotations and design doc refer to these IDs. Each requirement is written so a script can check it.

### 2.1 Functional requirements

| ID | Requirement | Priority | Checked by |
|---|---|---|---|
| FR1 | E-mail addresses are unique case-insensitively (`Ann@x.com` and `ann@X.com` cannot both exist). Users are deactivated (`is_active = false`), never deleted while they own orders. | Must | A05, A08 |
| FR2 | A user has zero or more saved addresses and at most one default address. | Must | A09 |
| FR3 | A product has a unique SKU, a non-negative price and a category label. | Must | A10 |
| FR4 | An order has a buyer, one currency, a shipping-address snapshot (`ship_to`), at least one line, and `total_cents` equal to the sum of `quantity * unit_price_cents` over its lines. | Must | A03, A04, A11 |
| FR5 | A line records the unit price the customer paid (snapshot), a positive quantity, and is unique per `(order_id, line_no)`. Later catalog price changes must not change old lines. | Must | A10, T-price (section 11.2) |
| FR6 | Order status moves only along: `pending` to `paid` or `cancelled`; `paid` to `shipped`, `cancelled` or `refunded`; `shipped` to `delivered`; `delivered` to `refunded`. The database rejects any other transition. | Must | A06 |
| FR7 | Every status change from the go-live date 2025-01-01 is recorded as an event (`order_id`, `seq`, `from_status`, `to_status`, `occurred_at`), and the latest event's `to_status` equals `orders.status`. Orders before go-live have no events (documented gap). | Must | A06, A07 |
| FR8 | An order has zero or more payment attempts. Each has an amount greater than zero, a method, a status and a client-supplied idempotency key that is unique across all payments. | Must | A10, A12 |
| FR9 | Referential integrity: no order without a user, no line without an order and a product, no payment or event without an order. Parent rows with children cannot be deleted. | Must | A02, A08 |
| FR10 | Customers list their orders newest first with keyset pagination that is stable while new orders arrive. | Must | Q02 to Q04 |
| FR11 | Ops list the oldest pending orders. | Must | Q08 |
| FR12 | Finance gets daily revenue for a month and the top 10 products by units for a month. | Should | Q11, Q12 |
| FR13 | Placing an order (header, lines, payment attempt, events) is one transaction that completes within budget under concurrency. | Must | W1 |

### 2.2 Non-functional requirements

| ID | Attribute | Target | How measured |
|---|---|---|---|
| NFR1 | Scale | At least 10,000,000 orders, 30,000,000 lines, 1,000,000 users, 100,000 products loaded and constraint-validated | A01, A02 |
| NFR2 | Read latency | Median of 7 warm runs of each of Q01 to Q12 within its budget (section 8) on the reference machine | `bench.sh` |
| NFR3 | Write latency | W1 (place-order transaction) average at most 10 ms at 8 concurrent clients, zero failed transactions | `pgbench` (section 11) |
| NFR4 | Storage | Total size of schema `shop` at most 12 GB at 10M orders (estimate: about 8 GB) | A14 |
| NFR5 | Integrity | All foreign keys validated; no `NOT VALID` constraints left | A02 |
| NFR6 | Index hygiene | Every non-constraint index serves a named access pattern; no unexpected zero-scan index after the benchmark | A13 |
| NFR7 | Evolvability | Each of the three migrations in section 10 runs with no lock stronger than `SHARE UPDATE EXCLUSIVE` held for longer than 1 second on a table over 1M rows (cut-over steps excepted, stated) | your migration log |
| NFR8 | Reproducibility | Every number in your report states the seed, the path (sdm or SQL), the Postgres settings and the machine | design doc appendix |

"Reference machine" means 8 cores, an SSD, Docker with 6 GB RAM, the Compose Postgres from the labs (`shared_buffers=256MB`). If yours is slower, set `SCALE` (for example `SCALE=2`) and every budget in `bench.sh` is multiplied by it. Record the factor and justify it; a factor above 3 needs an explanation.

### 2.3 Non-goals and constraints

* One PostgreSQL 16 primary. No sharding, no read replicas, no caching tier (those are later modules).
* Application code, authentication and the checkout UX are out of scope.
* Tax, shipping cost and promotions are out of scope. `total_cents` is the sum of lines.
* Currency conversion is out of scope; an order has exactly one currency and lines are priced in it. The schema does not cross-check against `products.currency` (a trade-off you must discuss, section 9, decision D7).
* Constraint: stay with the Lab 1 table names. Add tables if you need them; do not rename the four.

## 3. Estimation (you write this; here is the frame)

Fill the template's section 3 with at least these rows, deriving each with the arithmetic from lesson sections 6.3 and 8. Section 6.3 gives the order of magnitude you must reproduce within 25 percent; derive your numbers before reading it.

* Rows: users, products, orders, lines, payments, events, addresses.
* Row width and heap size per table (header 24 B, line pointer 4 B, alignment padding).
* Index size per index (index tuple header 8 B, line pointer 4 B, 90 percent leaf fill).
* Total storage and the largest single contributor.
* Peak load: assume 200 orders per second sustained for one hour at peak and 2,000 point reads per second. State what a 3x error in each assumption changes.

## 4. Conceptual ERD

Business view only: entities and how they relate, no keys, no types. This is what you would show the product manager.

```mermaid
erDiagram
  CUSTOMER ||--o{ ADDRESS : "saves"
  CUSTOMER ||--o{ CUSTOMER_ORDER : "places"
  CUSTOMER_ORDER ||--|{ ORDER_LINE : "consists of"
  PRODUCT ||--o{ ORDER_LINE : "is bought as"
  CUSTOMER_ORDER ||--o{ PAYMENT : "is paid by"
  CUSTOMER_ORDER ||--o{ STATUS_CHANGE : "goes through"
```

Reading it: a customer places many orders (possibly none); an order consists of one or more lines (a customer order with no lines is not a thing); a payment attempt belongs to exactly one order; status changes belong to exactly one order. `STATUS_CHANGE` is zero-or-more per order because of the pre-2025 gap (FR7); say so in your own copy.

## 5. Logical ERD

Tables, keys, types and relationships, still independent of storage details. Your submission must contain this diagram (or a justified improvement) with every PK, FK and unique constraint, and every cardinality justified in one sentence of your design doc.

```mermaid
erDiagram
  USERS ||--o{ ADDRESSES : "saves"
  USERS ||--o{ ORDERS : "places"
  ORDERS ||--|{ ORDER_ITEMS : "contains"
  PRODUCTS ||--o{ ORDER_ITEMS : "bought as"
  ORDERS ||--o{ PAYMENTS : "paid by"
  ORDERS ||--o{ ORDER_EVENTS : "history"
  USERS {
    bigint id PK
    text email UK "unique on lower(email)"
    text username
    char country
    text plan
    boolean is_active
    timestamptz created_at
    timestamptz last_login_at
  }
  ADDRESSES {
    bigint id PK
    bigint user_id FK
    boolean is_default "partial unique per user"
    char country
    text line1
    text city
    text postal_code
  }
  PRODUCTS {
    bigint id PK
    text sku UK
    text title
    text category
    bigint price_cents "current price"
    char currency
    int stock
    timestamptz created_at
  }
  ORDERS {
    bigint id PK
    bigint user_id FK
    text status "cache of latest event"
    bigint total_cents "denormalized sum of lines"
    char currency
    jsonb ship_to "address snapshot"
    timestamptz created_at
  }
  ORDER_ITEMS {
    bigint order_id PK, FK
    int line_no PK
    bigint product_id FK
    int quantity
    bigint unit_price_cents "price paid, snapshot"
  }
  PAYMENTS {
    bigint id PK
    bigint order_id FK
    text idempotency_key UK
    bigint amount_cents
    char currency
    text method
    text status
    timestamptz created_at
  }
  ORDER_EVENTS {
    bigint order_id PK, FK
    int seq PK
    text from_status
    text to_status
    timestamptz occurred_at
  }
```

Things the diagram deliberately does not show and you must decide and document: why `ORDERS` has no FK to `ADDRESSES` (snapshot, decision D5), why `ORDER_ITEMS.unit_price_cents` has no relationship to `PRODUCTS.price_cents` (snapshot, D3), and why `PAYMENTS` is not folded into `ORDERS` (D6).

## 6. Physical design expectations

### 6.1 DDL conventions (all graded)

1. Schema `shop`. Keys: `bigint GENERATED BY DEFAULT AS IDENTITY` on `users`, `products`, `orders`, `addresses`, `payments` (BY DEFAULT so bulk loads can supply ids). Composite natural keys on `order_items` and `order_events`.
2. Column order chosen to minimize alignment padding: 8-byte fixed columns first, then 4-byte, then variable-length. Show the arithmetic that justifies it (lesson 6.3, Lab 1 task 4).
3. Every column `NOT NULL` unless NULL carries meaning; list the nullable ones and the meaning (expected: `users.last_login_at`, `order_events.from_status`).
4. Every domain rule that can be a `CHECK`, `UNIQUE`, `FOREIGN KEY` or exclusion is one. Rules that cannot (total equals sum of lines; status equals latest event) are listed in the design doc with the test that guards them.
5. Foreign keys are `ON DELETE NO ACTION` (the default; deletes of parents with children fail), validated through `NOT VALID` then `VALIDATE CONSTRAINT` (lesson 12.1).
6. Money as `bigint` minor units with a `char(3)` currency. No floats, no `money` type.
7. Time as `timestamptz`. Status as `text` with a `CHECK` list (defend against enum and lookup table in D4).
8. Constraints are named (`orders_status_ck`, `order_items_order_fk`, ...) so error messages in tests are matchable.

### 6.2 Reference DDL for the new tables and the changes to the base tables

Your base tables follow Lab 1 with the conventions above. Use this for the added tables (you may improve it; if you do, say what and why). It was written for PostgreSQL 16.

```sql
CREATE SCHEMA IF NOT EXISTS shop;
SET search_path = shop, public;

CREATE TABLE users (
  id            bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  created_at    timestamptz NOT NULL,
  last_login_at timestamptz,
  username      text NOT NULL,
  email         text NOT NULL,
  country       char(2) NOT NULL,
  plan          text NOT NULL,
  is_active     boolean NOT NULL DEFAULT true,
  CONSTRAINT users_plan_ck  CHECK (plan IN ('free','pro','enterprise')),
  CONSTRAINT users_email_ck CHECK (position('@' IN email) > 1)
);

CREATE TABLE products (
  id          bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  price_cents bigint NOT NULL,
  created_at  timestamptz NOT NULL,
  stock       int NOT NULL,
  sku         text NOT NULL,
  title       text NOT NULL,
  category    text NOT NULL,
  currency    char(3) NOT NULL,
  CONSTRAINT products_price_ck CHECK (price_cents >= 0),
  CONSTRAINT products_stock_ck CHECK (stock >= 0)
);

CREATE TABLE orders (
  id          bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  user_id     bigint NOT NULL,
  total_cents bigint NOT NULL,
  created_at  timestamptz NOT NULL,
  status      text NOT NULL,
  currency    char(3) NOT NULL,
  ship_to     jsonb NOT NULL DEFAULT '{}'::jsonb,
  CONSTRAINT orders_status_ck CHECK (status IN ('pending','paid','shipped','delivered','cancelled','refunded')),
  CONSTRAINT orders_total_ck  CHECK (total_cents >= 0),
  CONSTRAINT orders_ship_to_ck CHECK (ship_to = '{}'::jsonb OR ship_to ?& ARRAY['line1','city','country'])
);

CREATE TABLE order_items (
  order_id         bigint NOT NULL,
  product_id       bigint NOT NULL,
  unit_price_cents bigint NOT NULL,
  line_no          int NOT NULL,
  quantity         int NOT NULL,
  PRIMARY KEY (order_id, line_no),
  CONSTRAINT order_items_qty_ck   CHECK (quantity > 0),
  CONSTRAINT order_items_price_ck CHECK (unit_price_cents >= 0),
  CONSTRAINT order_items_line_ck  CHECK (line_no > 0)
);

CREATE TABLE addresses (
  id          bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  user_id     bigint NOT NULL,
  is_default  boolean NOT NULL DEFAULT false,
  country     char(2) NOT NULL,
  line1       text NOT NULL,
  city        text NOT NULL,
  postal_code text NOT NULL
);

CREATE TABLE payments (
  id              bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
  order_id        bigint NOT NULL,
  amount_cents    bigint NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  currency        char(3) NOT NULL,
  method          text NOT NULL,
  status          text NOT NULL,
  idempotency_key text NOT NULL,
  CONSTRAINT payments_amount_ck CHECK (amount_cents > 0),
  CONSTRAINT payments_method_ck CHECK (method IN ('card','wallet','bank_transfer')),
  CONSTRAINT payments_status_ck CHECK (status IN ('authorized','captured','failed','refunded')),
  CONSTRAINT payments_idem_uq   UNIQUE (idempotency_key)
);

CREATE TABLE order_events (
  order_id    bigint NOT NULL,
  seq         int NOT NULL,
  occurred_at timestamptz NOT NULL DEFAULT now(),
  from_status text,
  to_status   text NOT NULL,
  PRIMARY KEY (order_id, seq),
  CONSTRAINT order_events_transition_ck CHECK (
       (seq = 1 AND from_status IS NULL AND to_status = 'pending')
    OR (seq > 1 AND from_status IS NOT NULL AND (from_status, to_status) IN (
         ('pending','paid'), ('pending','cancelled'),
         ('paid','shipped'), ('paid','cancelled'), ('paid','refunded'),
         ('shipped','delivered'), ('delivered','refunded')))
  )
);

-- Staging table for the sdm path (section 7.2). Dropped after the load.
CREATE UNLOGGED TABLE orders_stage (
  id bigint, user_id bigint, status text, total_cents bigint, currency char(3), created_at timestamptz);
```

Notes you must be able to defend: the `seq = 1` branch makes the creation event explicit; `from_status IS NOT NULL` in the second branch closes a hole (a row comparison with NULL yields NULL, and a CHECK passes on NULL); `ship_to = '{}'` is the marker for pre-snapshot history (a trade-off, D5); `orders_stage` is `UNLOGGED` because it is disposable.

Foreign keys, added after the load (section 7.4):

```sql
ALTER TABLE addresses    ADD CONSTRAINT addresses_user_fk    FOREIGN KEY (user_id)    REFERENCES users(id)    NOT VALID;
ALTER TABLE orders       ADD CONSTRAINT orders_user_fk       FOREIGN KEY (user_id)    REFERENCES users(id)    NOT VALID;
ALTER TABLE order_items  ADD CONSTRAINT order_items_order_fk   FOREIGN KEY (order_id)   REFERENCES orders(id)   NOT VALID;
ALTER TABLE order_items  ADD CONSTRAINT order_items_product_fk FOREIGN KEY (product_id) REFERENCES products(id) NOT VALID;
ALTER TABLE payments     ADD CONSTRAINT payments_order_fk    FOREIGN KEY (order_id)   REFERENCES orders(id)   NOT VALID;
ALTER TABLE order_events ADD CONSTRAINT order_events_order_fk FOREIGN KEY (order_id)  REFERENCES orders(id)   NOT VALID;
-- then, one statement each:  ALTER TABLE <t> VALIDATE CONSTRAINT <name>;
```

### 6.3 Expected sizes (estimates; reconcile within 25 percent or explain)

Derived with the lesson's arithmetic; recompute them yourself before looking, then compare with `pg_relation_size` after the load.

| Object | Rows | Bytes per row or entry | Estimate |
|---|---|---|---|
| `orders` heap | 10,000,000 | 84 (24 header + 50 data + padding to 8, plus 4 line pointer; `status` about 9 B, `currency` 4 B, empty `ship_to` 5 B) | about 0.84 GB |
| `order_items` heap | 30,000,000 | 60 (24 + 32 + 4 line pointer, no internal padding after the reorder) | about 1.8 GB |
| `order_items` PK | 30,000,000 | 28 (8 header + 12 data = 20, rounded to 24, plus 4), 90 percent fill | about 0.93 GB |
| `order_items_product_ix` | 30,000,000 | 28 (24 + 4), no duplicate keys so no deduplication, 90 percent fill | about 0.93 GB |
| `orders_user_recent_ix` | 10,000,000 | 36 (8 + 8 + 8 + 8, plus 4) at 90 percent fill | about 0.40 GB |
| `orders_created_cover_ix` | 10,000,000 | 52 (key and included columns 40, header 8, rounded to 48, plus 4) at 90 percent | about 0.58 GB |
| `orders_pending_ix` | about 500,000 | 28 at 90 percent | about 16 MB |
| everything in `shop` | | | about 8 GB (heap about 4 GB, indexes about 4 GB) |

---

## 7. Loading 10M+ orders

Target volumes: 1,000,000 users; 100,000 products; 10,000,000 orders; about 30,000,000 lines; about 9,000,000 payments; events for orders created on or after 2025-01-01 (about 1.7 million orders, about 4 million events); 1,000,000 addresses. Disk needed: about 25 GB free (data, indexes, WAL, staging). Time (hardware-dependent): 15 to 45 minutes for the whole load.

Set up once (from the repo root). The helpers match Lab 1.

```sh
docker compose -f infra/compose/postgres.yml up -d --wait
export COMPOSE=infra/compose/postgres.yml
pg()   { docker compose -f "$COMPOSE" exec -T postgres psql -U app -d app -v ON_ERROR_STOP=1 -X "$@"; }
pgi()  { docker compose -f "$COMPOSE" exec postgres psql -U app -d app; }          # interactive (psql variables and \timing stick)
pgb()  { docker compose -f "$COMPOSE" exec -T postgres pgbench -U app "$@" app; }   # database name goes last
pgfile() { docker compose -f "$COMPOSE" exec -T postgres sh -c "cat > /tmp/$1"; }
load() { pg -c "\\copy $1 FROM STDIN WITH (FORMAT csv)"; }                          # usage: ... | load "shop.users (id,username,...)"
```

Create the tables of section 6.2 (without the foreign keys and secondary indexes: loading into bare tables is several times faster, and section 7.4 builds everything afterward). Use `pgi`, then paste the DDL.

### 7.1 Which path

Option A uses `sdm` (needs `cargo build --release` in `tools/`). Option B is pure SQL (no toolbox). Both produce the same shape: skewed buyers (a few heavy users), skewed products (a few hot ones), mean 3 lines per order. Use one path and record which. The data differ in detail, so benchmark budgets are set with margin for both.

### 7.2 Option A: `sdm`

Every call passes an explicit `--seed`. Flags used are exactly those in `tools/CONTRACT.md`.

```sh
sdm gen users       --count 1m  --seed 301 --no-header | load "shop.users (id,username,email,country,plan,created_at,last_login_at,is_active)"
sdm gen products    --count 100k --seed 302 --categories 50 --no-header | load "shop.products (id,sku,title,category,price_cents,currency,stock,created_at)"
sdm gen order-items --orders 10m --seed 304 --products 100k --items-per-order mean:3 --product-skew zipf:1.1 --no-header | load "shop.order_items (order_id,line_no,product_id,quantity,unit_price_cents)"
sdm gen orders      --count 10m --seed 303 --users 1m --user-skew zipf:1.1 --no-header | load "shop.orders_stage (id,user_id,status,total_cents,currency,created_at)"
```

`sdm gen orders` produces its own `total_cents`, which does not equal the sum of that order's lines (the generators are independent). FR4 says it must, so rebuild the totals while moving staging rows into `orders`:

```sql
SET search_path = shop, public;
INSERT INTO orders (id, user_id, total_cents, created_at, status, currency)
SELECT s.id, s.user_id, COALESCE(t.total, 0), s.created_at, s.status, s.currency
FROM orders_stage s
LEFT JOIN (SELECT order_id, sum(quantity * unit_price_cents)::bigint AS total
           FROM order_items GROUP BY order_id) t ON t.order_id = s.id
ORDER BY s.id;
DROP TABLE orders_stage;
-- FR4 needs at least one line. If this count is not 0, delete those orders (and say how many in your notebook).
SELECT count(*) AS orders_without_lines FROM orders o WHERE NOT EXISTS (SELECT 1 FROM order_items i WHERE i.order_id = o.id);
```

### 7.3 Option B: pure SQL fallback (`generate_series`)

Paste into `pgi`. `setseed` makes it repeatable on the same Postgres version and plan (not identical to `sdm`). Expect 10 to 30 minutes for the large inserts.

```sql
\set n_users 1000000
\set n_products 100000
\set n_orders 10000000
SET search_path = shop, public;
SET synchronous_commit = off;           -- load only; safe because you can reload
SELECT setseed(0.42);

INSERT INTO users (id, created_at, last_login_at, username, email, country, plan, is_active)
SELECT g, timestamptz '2020-01-01' + r.c * interval '2191 days',
       timestamptz '2020-01-01' + (r.c + (1 - r.c) * r.d) * interval '2191 days',
       'user' || g, 'user' || g || '@example.com',
       (ARRAY['US','IN','BR','DE','GB','FR','JP','KR','CA','AU'])[1 + floor(10 * r.a ^ 2)::int],
       CASE WHEN r.b < 0.90 THEN 'free' WHEN r.b < 0.99 THEN 'pro' ELSE 'enterprise' END,
       r.d < 0.9
FROM generate_series(1, :n_users) g,
     LATERAL (SELECT random() a, random() b, random() c, random() d WHERE g IS NOT NULL OFFSET 0) r;

INSERT INTO products (id, price_cents, created_at, stock, sku, title, category, currency)
SELECT g, (199 + floor(exp(r.a * 8)))::bigint, timestamptz '2020-01-01' + r.b * interval '2191 days',
       floor(r.b * 1000)::int, 'SKU-' || lpad(g::text, 8, '0'), 'Product ' || g, 'cat' || (1 + (g % 50)), 'USD'
FROM generate_series(1, :n_products) g,
     LATERAL (SELECT random() a, random() b WHERE g IS NOT NULL OFFSET 0) r;

-- Lines first (1 to 5 per order, mean 3), so order totals can be computed from them.
INSERT INTO order_items (order_id, product_id, unit_price_cents, line_no, quantity)
SELECT o, 1 + floor(:n_products * random() ^ 3)::bigint, (200 + floor(random() * 20000))::bigint, ln, 1 + floor(random() * 3)::int
FROM generate_series(1, :n_orders) o, LATERAL generate_series(1, 1 + (o % 5)::int) ln;

-- created_at grows with id (like real life); users are skewed toward low ids.
INSERT INTO orders (id, user_id, total_cents, created_at, status, currency)
SELECT g, 1 + floor(:n_users * r.a ^ 2)::bigint, t.total,
       timestamptz '2020-01-01' + (g::float8 / :n_orders) * interval '2191 days',
       CASE WHEN r.b < 0.05 THEN 'pending' WHEN r.b < 0.15 THEN 'paid' WHEN r.b < 0.25 THEN 'shipped'
            WHEN r.b < 0.90 THEN 'delivered' WHEN r.b < 0.95 THEN 'cancelled' ELSE 'refunded' END,
       'USD'
FROM generate_series(1, :n_orders) g
CROSS JOIN LATERAL (SELECT random() a, random() b WHERE g IS NOT NULL OFFSET 0) r
JOIN (SELECT order_id, sum(quantity * unit_price_cents)::bigint AS total FROM order_items GROUP BY order_id) t ON t.order_id = g;
RESET synchronous_commit;
```

### 7.4 Common steps after either path

Derived tables, identity sequences, constraints, indexes, statistics. Paste into `pgi`. The `maintenance_work_mem` and parallel settings only speed up index builds; adjust to your Docker VM.

```sql
SET search_path = shop, public;

-- Addresses: one default address per user.
INSERT INTO addresses (user_id, is_default, country, line1, city, postal_code)
SELECT id, true, country, id || ' Main St', 'City' || (id % 500), lpad((id % 100000)::text, 5, '0') FROM users ORDER BY id;

-- Payments: one captured (or refunded) attempt for every order that was paid.
INSERT INTO payments (order_id, amount_cents, created_at, currency, method, status, idempotency_key)
SELECT id, total_cents, created_at + interval '1 minute', currency, 'card',
       CASE WHEN status = 'refunded' THEN 'refunded' ELSE 'captured' END, 'load-' || id
FROM orders WHERE status IN ('paid','shipped','delivered','refunded') AND total_cents > 0 ORDER BY id;

-- Events only from go-live: replay the shortest legal path to each order's current status.
WITH x AS (
  SELECT id, created_at,
         CASE status
           WHEN 'pending'   THEN ARRAY['pending']
           WHEN 'paid'      THEN ARRAY['pending','paid']
           WHEN 'shipped'   THEN ARRAY['pending','paid','shipped']
           WHEN 'delivered' THEN ARRAY['pending','paid','shipped','delivered']
           WHEN 'cancelled' THEN ARRAY['pending','cancelled']
           WHEN 'refunded'  THEN ARRAY['pending','paid','refunded']
         END AS path
  FROM orders WHERE created_at >= timestamptz '2025-01-01')
INSERT INTO order_events (order_id, seq, occurred_at, from_status, to_status)
SELECT x.id, n, x.created_at + (n - 1) * interval '1 hour', CASE WHEN n = 1 THEN NULL ELSE x.path[n - 1] END, x.path[n]
FROM x, LATERAL generate_series(1, cardinality(x.path)) n;

-- Identity sequences must continue after the loaded ids (the load supplied explicit ids).
SELECT setval(pg_get_serial_sequence('shop.users',     'id'), (SELECT max(id) FROM users));
SELECT setval(pg_get_serial_sequence('shop.products',  'id'), (SELECT max(id) FROM products));
SELECT setval(pg_get_serial_sequence('shop.orders',    'id'), (SELECT max(id) FROM orders));
SELECT setval(pg_get_serial_sequence('shop.addresses', 'id'), (SELECT max(id) FROM addresses));
SELECT setval(pg_get_serial_sequence('shop.payments',  'id'), (SELECT max(id) FROM payments));

-- Foreign keys: NOT VALID (instant), then VALIDATE one at a time; time each.
-- (statements from section 6.2, followed by)
-- ALTER TABLE addresses VALIDATE CONSTRAINT addresses_user_fk;  ... and so on for all six.

-- Indexes (section 9 explains each).
SET maintenance_work_mem = '1GB';
SET max_parallel_maintenance_workers = 4;
CREATE UNIQUE INDEX users_email_lower_uq    ON users (lower(email));
CREATE UNIQUE INDEX products_sku_uq         ON products (sku);
CREATE INDEX products_category_price_ix     ON products (category, price_cents, id);
CREATE INDEX orders_user_recent_ix          ON orders (user_id, created_at DESC, id DESC);
CREATE INDEX orders_created_cover_ix        ON orders (created_at) INCLUDE (id, status, total_cents);
CREATE INDEX orders_pending_ix              ON orders (created_at, id) WHERE status = 'pending';
CREATE INDEX order_items_product_ix         ON order_items (product_id, order_id);
CREATE INDEX payments_order_ix              ON payments (order_id);
CREATE INDEX addresses_user_ix              ON addresses (user_id);
CREATE UNIQUE INDEX addresses_one_default_uq ON addresses (user_id) WHERE is_default;
```

Then, in the host shell: `pg -c "VACUUM (ANALYZE) shop.users, shop.products, shop.orders, shop.order_items, shop.payments, shop.order_events, shop.addresses"`. VACUUM sets the visibility map, which the index-only plans of Q11 and Q12 need; skipping it is a classic way to fail the budget and not know why.

---

## 8. Access patterns, index plan, and the 12 benchmark queries

### 8.1 Access patterns

Frequencies assume the peak load from your estimation (2,000 point reads per second, 200 orders per second).

| # | Access pattern | Peak rate | Latency target | Served by |
|---|---|---|---|---|
| AP1 | Fetch one order with its lines | 300/s | 2 ms | `orders` PK, `order_items` PK |
| AP2 | A customer's most recent orders, keyset paginated | 800/s | 5 ms | `orders_user_recent_ix` |
| AP3 | Product by SKU | 400/s | 1 ms | `products_sku_uq` |
| AP4 | Browse a category by price | 300/s | 5 ms | `products_category_price_ix` |
| AP5 | Login by e-mail (case-insensitive) | 100/s | 1 ms | `users_email_lower_uq` |
| AP6 | Ops: oldest pending orders | 2/s | 10 ms | `orders_pending_ix` (partial) |
| AP7 | Lifetime spend of a customer | 50/s | 3 ms | `orders_user_recent_ix` + heap |
| AP8 | Recent lines of a hot product | 20/s | 10 ms | `order_items_product_ix` + `orders` PK |
| AP9 | Finance: daily revenue, month | 0.1/s | 600 ms | `orders_created_cover_ix` (index-only) |
| AP10 | Finance: top products, month | 0.1/s | 3 s | `orders_created_cover_ix` + `order_items` PK |
| AP11 | Place an order (write, 1 + 3 + 1 + 2 rows plus 1 update) | 200/s | 10 ms average | PKs, `payments_idem_uq`, FK checks |
| AP12 | Payments of an order (reconciliation) | 10/s | 5 ms | `payments_order_ix` |

### 8.2 Index plan (defend each)

For every index in section 7.4, your design doc states: the access pattern it serves, the query it was built for, its estimated and measured size, its write cost (each index adds one more entry per insert; HOT updates are lost when an indexed column changes), and the test that proves it is used (`EXPLAIN` output or `pg_stat_user_indexes.idx_scan`). Also list the indexes you considered and rejected, with the reason. Minimum: an index on `orders(status)` alone (low selectivity), a GIN index on `ship_to`, a BRIN index on `orders(created_at)` (see stretch goal S3), and an index on `products(title)`.

Two indexes have no benchmark query by design (`payments_order_ix` for AP12 and FK enforcement, `addresses_user_ix` for address lookup and FK enforcement). Acceptance test A13 allows them to show zero scans. Every other non-constraint index must have scans after the benchmark.

### 8.3 The queries and budgets

The budgets are medians of 7 warm runs on the reference machine, for `EXPLAIN (ANALYZE)` execution time. Parameters are chosen by `bench.sh` from your data (typical user, heavy user, hot product), so the file works on both load paths. Save this as `queries.sql`; the `-- @Qnn budget_ms` lines are markers read by `bench.sh`.

```sql
-- @Q01 2
SELECT o.id, o.user_id, o.status, o.total_cents, o.currency, o.created_at,
       i.line_no, i.product_id, i.quantity, i.unit_price_cents
FROM orders o JOIN order_items i ON i.order_id = o.id
WHERE o.id = @TYPICAL_ORDER@ ORDER BY i.line_no;
-- @Q02 3
SELECT id, status, total_cents, created_at FROM orders
WHERE user_id = @TYPICAL_USER@ ORDER BY created_at DESC, id DESC LIMIT 20;
-- @Q03 5
SELECT id, status, total_cents, created_at FROM orders
WHERE user_id = @HEAVY_USER@ ORDER BY created_at DESC, id DESC LIMIT 20;
-- @Q04 5
SELECT id, status, total_cents, created_at FROM orders
WHERE user_id = @HEAVY_USER@ AND (created_at, id) < (timestamptz '2025-06-01', 9223372036854775807)
ORDER BY created_at DESC, id DESC LIMIT 20;
-- @Q05 1
SELECT id, sku, title, price_cents FROM products WHERE sku = '@SKU@';
-- @Q06 5
SELECT id, sku, title, price_cents FROM products
WHERE category = '@CATEGORY@' ORDER BY price_cents, id LIMIT 24;
-- @Q07 1
SELECT id, username, plan, is_active FROM users WHERE lower(email) = lower('@EMAIL@');
-- @Q08 10
SELECT id, user_id, created_at FROM orders WHERE status = 'pending' ORDER BY created_at, id LIMIT 100;
-- @Q09 3
SELECT count(*), COALESCE(sum(total_cents), 0) FROM orders
WHERE user_id = @TYPICAL_USER@ AND status IN ('paid','shipped','delivered');
-- @Q10 10
SELECT i.order_id, i.quantity, i.unit_price_cents, o.status
FROM order_items i JOIN orders o ON o.id = i.order_id
WHERE i.product_id = @HOT_PRODUCT@ ORDER BY i.order_id DESC LIMIT 50;
-- @Q11 600
SELECT date_trunc('day', created_at) AS day, count(*) AS orders, sum(total_cents) AS revenue_cents
FROM orders
WHERE created_at >= timestamptz '2025-11-01' AND created_at < timestamptz '2025-12-01'
  AND status IN ('paid','shipped','delivered')
GROUP BY 1 ORDER BY 1;
-- @Q12 3000
SELECT i.product_id, sum(i.quantity) AS units
FROM orders o JOIN order_items i ON i.order_id = o.id
WHERE o.created_at >= timestamptz '2025-11-01' AND o.created_at < timestamptz '2025-12-01'
  AND o.status IN ('paid','shipped','delivered')
GROUP BY i.product_id ORDER BY units DESC LIMIT 10;
```

| Query | Pattern | Budget (ms) | Expected plan shape |
|---|---|---|---|
| Q01 | AP1 | 2 | two PK lookups (index scan or nested loop) |
| Q02 | AP2, typical user | 3 | index scan on `orders_user_recent_ix`, no sort |
| Q03 | AP2, heaviest user | 5 | same plan; cost independent of the user's total orders because of `LIMIT 20` |
| Q04 | AP2, page 2 | 5 | same index with the row comparison as an index condition |
| Q05 | AP3 | 1 | index scan on `products_sku_uq` |
| Q06 | AP4 | 5 | index scan on `products_category_price_ix`, no sort |
| Q07 | AP5 | 1 | index scan on `users_email_lower_uq` (the expression matches) |
| Q08 | AP6 | 10 | index scan on `orders_pending_ix`, no sort |
| Q09 | AP7 | 3 | index scan on `orders_user_recent_ix`, filter on status |
| Q10 | AP8 | 10 | backward scan on `order_items_product_ix`, then up to 50 PK lookups |
| Q11 | AP9 | 600 | index-only scan on `orders_created_cover_ix` with low `Heap Fetches`, HashAggregate |
| Q12 | AP10 | 3000 | range on `orders_created_cover_ix`, nested loop or hash join into `order_items` PK, HashAggregate |

Report Q01 to Q12 with: median and maximum of the 7 runs, plan summary, rows scanned versus returned, and, for any query that misses budget, your diagnosis and fix (a missed budget with a correct diagnosis scores better than a pass you cannot explain). The write workload is W1 in section 11.

---

## 9. Trade-off review (written, at least six decisions)

Write one entry per decision in the template's section 7 format: options, criteria tied to requirement IDs, comparison with a number from your own measurements or arithmetic, decision, and "revisit if". The seven below are mandatory; add your own where you deviated from the reference DDL. A strong entry names the cost of the choice that won.

| ID | Decision | Options you must compare | Evidence you must bring |
|---|---|---|---|
| D1 | Primary key type for `orders` | identity `bigint`; UUIDv4; UUIDv7 | row, PK index and `orders_user_recent_ix` sizes for each (arithmetic: 16-byte keys), and the insert-rate effect from Lab 3 |
| D2 | `orders.total_cents` | stored (denormalized) and guarded by a test; computed on read from lines; maintained by trigger | Q03-style page cost with and without the join to lines at 20 rows per page; what breaks when the application forgets to update it |
| D3 | `unit_price_cents` on lines | snapshot column; join to current `products.price_cents`; price-history table with validity ranges | the FR5 test, plus the storage cost of the snapshot in bytes per line |
| D4 | Representation of status | `text` with `CHECK`; native enum; lookup table with FK | cost of adding a status value in each (lock, rewrite or not), row bytes, readability of error messages |
| D5 | Shipping address | JSON snapshot in `orders.ship_to`; FK to `addresses`; snapshot columns | what happens when a user edits or deletes an address (FR1, FR9), bytes per order, and the `'{}'` marker for old rows |
| D6 | Payments | separate table; columns on `orders`; ledger entries only | one scenario with a failed attempt then a retry; idempotency (FR8); what finance can reconcile |
| D7 | Currency | `char(3)` per order, unchecked against products; `CHECK` through a composite FK `(product_id, currency)`; currency on every line | the failure that the cheaper option permits, and what the stricter options cost in index bytes |

Optional additions that count toward the bar: covering index versus plain index for Q11 (write amplification measured with W1), composite PK versus surrogate id on `order_items`, partial versus full index for pending orders.

## 10. Migration plan for three requirement changes

The product team has told you three changes are coming. For each, write a runnable plan in expand, migrate, contract form (lesson 12.2, Lab 9). Each step names: the DDL, the lock it takes and for how long, whether it is reversible and how, and the check that proves the step worked. Rehearse each on your 10M-row database and record durations. Order matters: state why each step precedes the next, and which application versions must be running at each step.

### RC1: Hierarchical categories

Products move from a free-text `category` label to a category tree (for example `Electronics > Audio > Headphones`), with browse by any ancestor.

Expected shape: choose a hierarchy model (adjacency list, closure table, ltree or materialized path; justify against lesson 9.1 and Lab 4), then:

1. Expand: create `categories` (with `parent_id`, constraint that a node is not its own parent) and the closure table or path column if your model needs one. No lock on existing tables.
2. Expand: `ALTER TABLE products ADD COLUMN category_id bigint` (nullable, no default; metadata-only change). Add the FK as `NOT VALID`.
3. Dual write: the application writes both `category` and `category_id` (deploy before the backfill).
4. Backfill `category_id` from `category` in batches of 10,000 by primary key range with a pause between batches; measure replication-style load (WAL bytes) and dead tuples. At 100,000 products this is quick; say how the plan changes at 100 million.
5. Validate: `VALIDATE CONSTRAINT`; check that no row has NULL `category_id`; then `SET NOT NULL` through a `CHECK (category_id IS NOT NULL) NOT VALID` plus `VALIDATE` first so the `SET NOT NULL` is a catalog change.
6. Switch reads to `category_id`; keep writing both for one release.
7. Contract: stop writing `category`, drop `products_category_price_ix`, create `products_category_id_price_ix` (build `CONCURRENTLY` before the drop), drop the column. Q06 must stay within budget at every step; show the plan at each step.

### RC2: Erasure of personal data (GDPR style)

A user can ask to be erased. Orders, lines and payments must be kept for accounting. Nothing in `users`, `addresses` or `orders.ship_to` may identify the person afterward.

Expected shape: anonymize in place (not delete, because of FR9), with a marker. Steps: add `users.erased_at timestamptz` (nullable, metadata-only); extend the e-mail check so an erased user's address is `erased-<id>@invalid` (a unique value per row preserves the unique index); write the erasure routine as one transaction: scrub `users` columns, delete the user's `addresses`, set `orders.ship_to = '{}'` for the user's orders (uses `orders_user_recent_ix`; for a heavy user that is a large update: measure it, discuss batching, HOT updates and bloat), and write a row to an `erasure_log` table (user id, time, counts, no personal data). Verification: a query that finds the old e-mail anywhere in `users`, `addresses`, `orders.ship_to` returns nothing; every `orders.total_cents` reconciliation test still passes; Q02 for the erased user still works.

State what you cannot erase from: WAL, backups, replicas, and the `pg_stat_statements` text; say what the policy answer is (retention and encryption-key deletion are the usual answers).

### RC3: Cheap retention by partitioning `orders` by month

The business wants to drop orders older than 5 years in seconds, not hours.

Expected shape and the trap: a partitioned table's primary key and unique indexes must include the partition key, so `PRIMARY KEY (id)` becomes `PRIMARY KEY (id, created_at)`, and a foreign key from `order_items(order_id)` to `orders(id)` is no longer possible. You must choose and defend one of:

1. Add `order_created_at` to `order_items`, `payments` and `order_events`, make the FKs composite `(order_id, order_created_at)`. Cost: 8 bytes per child row (compute for 30M lines) and wider indexes.
2. Drop the FKs from children to `orders` and guard integrity with a periodic orphan check (test A02 becomes a query, not a constraint). Cost: lost enforcement; discuss why this is a real regression of FR9.
3. Partition the children too, by the same key (needs the date on each child anyway).

Whichever you choose: create the new partitioned table next to the old one, copy in batches by id range (or `INSERT ... SELECT` per partition), keep both in sync for the cut-over window (a trigger or dual writes), swap names in one short transaction (the cut-over lock is the one allowed exception to NFR7, state its measured duration), re-create indexes per partition (the partitioned-index syntax creates them for you), verify with the checksum idea from `sdm util checksum` or an order-independent `sum(hashtext(...))` over columns, and then rehearse `DROP TABLE orders_2020_01` versus `DELETE ... WHERE created_at < ...` and record both timings. Q02, Q08 and Q11 must stay within budget after the move (partition pruning, and per-partition indexes). If a budget cannot hold, say which and why.

---

## 11. Milestones and acceptance tests

### 11.1 Milestones

| # | Milestone | Done when |
|---|---|---|
| M0 | Environment | Compose Postgres is up; `pg -c "select version()"` shows 16.x; 25 GB free disk; machine and settings recorded in your notebook |
| M1 | Requirements, estimates, ERDs | Section 2 copied into your design doc with your own estimates; conceptual and logical ERDs render on GitHub; every FR maps to a table, constraint or test |
| M2 | Physical schema | DDL of section 6 applied to an empty database without errors; every convention in 6.1 satisfied; `\d+ shop.*` saved; column-order arithmetic written |
| M3 | Load | 10M orders, 30M lines loaded by one of the two paths; seeds and timings recorded; A01, A03, A04 pass (before FKs and indexes) |
| M4 | Integrity and indexes | FKs validated; indexes built; `VACUUM (ANALYZE)` done; A01 to A12 pass; index sizes versus estimates tabulated |
| M5 | Benchmarks | `bench.sh` run; all of Q01 to Q12 and W1 inside budget, or each miss diagnosed and fixed or explicitly accepted with a reason; A13 to A16 pass |
| M6 | Trade-off review | D1 to D7 (and any extras) written with measured evidence |
| M7 | Migrations rehearsed | RC1 to RC3 executed on the 10M-row database, step durations and lock observations logged, Q06, Q02, Q08, Q11 re-benchmarked after |
| M8 | Design document | All eleven sections of `templates/design-doc.md` filled, reviewed by a peer or by yourself 24 hours later against the rubric |

### 11.2 Acceptance scripts

Save as `lib.sh`, `accept.sh` and `bench.sh` in a directory outside the repo's tracked files, from the repo root run `bash accept.sh` and `bash bench.sh`. `SCALE` multiplies latency budgets; `MIN_ORDERS` lets you run the correctness tests on a small load while developing (default 10,000,000).

`lib.sh`:

```bash
#!/usr/bin/env bash
COMPOSE=${COMPOSE:-infra/compose/postgres.yml}
# PGOPTIONS puts schema shop on the search path of every session, so scripts can use bare table names.
pg()  { docker compose -f "$COMPOSE" exec -T -e PGOPTIONS='-c search_path=shop,public' postgres psql -U app -d app -v ON_ERROR_STOP=1 -X "$@"; }
pgb() { docker compose -f "$COMPOSE" exec -T -e PGOPTIONS='-c search_path=shop,public' postgres pgbench -U app "$@" app; }
q()   { pg -At -c "$1"; }                                           # scalar query: prints the result only
PASS=0; FAIL=0
pass() { PASS=$((PASS+1)); echo "PASS  $1"; }
fail() { FAIL=$((FAIL+1)); echo "FAIL  $1"; }
eq()   { [ "$2" = "$3" ] && pass "$1" || fail "$1 (got '$2', want '$3')"; }
ge()   { [ -n "$2" ] && awk -v a="$2" -v b="$3" 'BEGIN{exit !(a>=b)}' && pass "$1" || fail "$1 (got $2, want >= $3)"; }
le()   { [ -n "$2" ] && awk -v a="$2" -v b="$3" 'BEGIN{exit !(a<=b)}' && pass "$1" || fail "$1 (got $2, want <= $3)"; }
# expect_fail NAME PATTERN SQL : the SQL must fail with an error mentioning PATTERN; it is always rolled back.
expect_fail() {
  local out
  if out=$(pg -c "BEGIN; $3; ROLLBACK;" 2>&1); then
    fail "$1 (statement unexpectedly succeeded)"; return
  fi
  echo "$out" | grep -qi "$2" && pass "$1" || fail "$1 (wrong error: $(echo "$out" | head -n1))"
}
summary() { echo "passed=$PASS failed=$FAIL"; [ "$FAIL" -eq 0 ]; }
```

`accept.sh` (correctness; run after M4, and again after the benchmark for A13 to A16):

```bash
#!/usr/bin/env bash
. "$(dirname "$0")/lib.sh"
MIN_ORDERS=${MIN_ORDERS:-10000000}

# --- scale and integrity ---------------------------------------------------------------
ge "A01 orders loaded"                  "$(q 'SELECT count(*) FROM orders')" "$MIN_ORDERS"
eq "A02 all constraints validated"      "$(q "SELECT count(*) FROM pg_constraint WHERE connamespace = 'shop'::regnamespace AND NOT convalidated")" 0
eq "A02b six foreign keys exist"        "$(q "SELECT count(*) FROM pg_constraint WHERE connamespace = 'shop'::regnamespace AND contype = 'f'")" 6
eq "A03 totals equal sum of lines"      "$(q 'SELECT count(*) FROM orders o JOIN (SELECT order_id, sum(quantity*unit_price_cents) AS t FROM order_items GROUP BY order_id) s ON s.order_id = o.id WHERE o.total_cents <> s.t')" 0
eq "A04 every order has a line"         "$(q 'SELECT count(*) FROM orders o WHERE NOT EXISTS (SELECT 1 FROM order_items i WHERE i.order_id = o.id)')" 0

# --- constraints behave ------------------------------------------------------------------
expect_fail "A05 e-mail unique ignoring case" "users_email_lower_uq" \
  "INSERT INTO users (created_at, username, email, country, plan) SELECT now(), 'dup', upper(email), 'US', 'free' FROM users LIMIT 1"
expect_fail "A06 illegal transition rejected" "order_events_transition_ck" \
  "INSERT INTO order_events (order_id, seq, from_status, to_status) VALUES (1, 99, 'delivered', 'pending')"
eq "A07 status equals latest event since go-live" "$(q "SELECT count(*) FROM orders o LEFT JOIN LATERAL (SELECT to_status FROM order_events e WHERE e.order_id = o.id ORDER BY seq DESC LIMIT 1) l ON true WHERE o.created_at >= timestamptz '2025-01-01' AND o.status IS DISTINCT FROM l.to_status")" 0
expect_fail "A08 cannot delete a user with orders" "violates foreign key" \
  "DELETE FROM users WHERE id = (SELECT user_id FROM orders LIMIT 1)"
expect_fail "A09 at most one default address" "addresses_one_default_uq" \
  "INSERT INTO addresses (user_id, is_default, country, line1, city, postal_code) SELECT user_id, true, 'US', 'x', 'y', 'z' FROM addresses WHERE is_default LIMIT 1"
expect_fail "A10a negative price rejected"    "order_items_price_ck" \
  "INSERT INTO order_items (order_id, product_id, unit_price_cents, line_no, quantity) VALUES (1, 1, -1, 999, 1)"
expect_fail "A10b zero quantity rejected"     "order_items_qty_ck" \
  "INSERT INTO order_items (order_id, product_id, unit_price_cents, line_no, quantity) VALUES (1, 1, 100, 999, 0)"
expect_fail "A10c zero payment rejected"      "payments_amount_ck" \
  "INSERT INTO payments (order_id, amount_cents, currency, method, status, idempotency_key) VALUES (1, 0, 'USD', 'card', 'captured', 'zero')"
expect_fail "A11 ship_to needs keys"          "orders_ship_to_ck" \
  "INSERT INTO orders (user_id, total_cents, created_at, status, currency, ship_to) VALUES (1, 0, now(), 'pending', 'USD', '{\"x\":1}')"
expect_fail "A12 idempotency key unique"      "payments_idem_uq" \
  "INSERT INTO payments (order_id, amount_cents, currency, method, status, idempotency_key) SELECT order_id, 1, 'USD', 'card', 'captured', idempotency_key FROM payments LIMIT 1"

# --- price snapshot (FR5): changing the catalog price must not change old lines ----------------
before=$(q "SELECT sum(unit_price_cents) FROM order_items WHERE order_id <= 1000")
out=$(printf '%s\n' "BEGIN;" "UPDATE products SET price_cents = price_cents + 1;" "SELECT sum(unit_price_cents) FROM order_items WHERE order_id <= 1000;" "ROLLBACK;" | pg -At | tail -n2 | head -n1)
eq "T-price catalog change leaves lines untouched" "$out" "$before"

# --- design hygiene (run A13 to A15 after bench.sh so index statistics exist) -----------------------
eq "A12b all indexes valid"             "$(q "SELECT count(*) FROM pg_index i JOIN pg_class c ON c.oid = i.indrelid WHERE c.relnamespace = 'shop'::regnamespace AND NOT i.indisvalid")" 0
eq "A13 no unexpected unused index"     "$(q "SELECT count(*) FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid WHERE s.schemaname = 'shop' AND NOT i.indisunique AND NOT i.indisprimary AND s.idx_scan = 0 AND s.indexrelname NOT IN ('payments_order_ix','addresses_user_ix')")" 0
le "A14 schema size under 12 GB (bytes)" "$(q "SELECT sum(pg_total_relation_size(c.oid)) FROM pg_class c WHERE c.relnamespace = 'shop'::regnamespace AND c.relkind = 'r'")" 12884901888
summary
```

`bench.sh` (A15 for Q01 to Q12, A16 for W1):

```bash
#!/usr/bin/env bash
. "$(dirname "$0")/lib.sh"
SCALE=${SCALE:-1}
QUERIES=${QUERIES:-queries.sql}
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT

# Parameters chosen from the data, not hard-coded, so both load paths work.
ORD=$(q 'SELECT max(id)/2 FROM orders')
P_TYPICAL_ORDER=$ORD
P_TYPICAL_USER=$(q "SELECT user_id FROM orders WHERE id = $ORD")
P_HEAVY_USER=$(q 'SELECT user_id FROM orders GROUP BY user_id ORDER BY count(*) DESC LIMIT 1')
P_SKU=$(q 'SELECT sku FROM products WHERE id = (SELECT max(id)/2 FROM products)')
P_CATEGORY=$(q 'SELECT category FROM products WHERE id = 1')
P_EMAIL=$(q 'SELECT email FROM users WHERE id = (SELECT max(id)/2 FROM users)')
P_HOT_PRODUCT=$(q 'SELECT product_id FROM order_items GROUP BY product_id ORDER BY count(*) DESC LIMIT 1')
echo "params: order=$ORD user=$P_TYPICAL_USER heavy=$P_HEAVY_USER product=$P_HOT_PRODUCT category=$P_CATEGORY"

# Split queries.sql into $tmp/Qnn.sql and $tmp/Qnn.budget
awk -v dir="$tmp" '/^-- @Q/ { n = substr($2, 2); f = dir "/" n ".sql"; print $3 > (dir "/" n ".budget"); next } f { print > f }' "$QUERIES"

pg -c "SELECT pg_stat_reset()" >/dev/null
for f in "$tmp"/Q*.sql; do
  n=$(basename "$f" .sql); budget=$(cat "$tmp/$n.budget")
  sql=$(sed -e "s|@TYPICAL_ORDER@|$P_TYPICAL_ORDER|g" -e "s|@TYPICAL_USER@|$P_TYPICAL_USER|g" -e "s|@HEAVY_USER@|$P_HEAVY_USER|g" \
            -e "s|@SKU@|$P_SKU|g" -e "s|@CATEGORY@|$P_CATEGORY|g" -e "s|@EMAIL@|$P_EMAIL|g" -e "s|@HOT_PRODUCT@|$P_HOT_PRODUCT|g" "$f")
  times=""
  for i in 1 2 3 4 5 6 7 8; do                                   # run 1 warms the cache and is discarded
    t=$(pg -At -c "EXPLAIN (ANALYZE, TIMING OFF) $sql" | awk '/Execution Time/ {print $3}')
    [ "$i" -gt 1 ] && times="$times $t"
  done
  med=$(echo $times | tr ' ' '\n' | sort -n | sed -n 4p)
  max=$(echo $times | tr ' ' '\n' | sort -n | tail -n1)
  le "A15 $n median ${med} ms (max ${max} ms) within budget ${budget} ms x ${SCALE}" "$med" "$(awk -v b="$budget" -v s="$SCALE" 'BEGIN{print b*s}')"
done

# W1: place-order transaction under 8 concurrent clients.
pgfile() { docker compose -f "$COMPOSE" exec -T postgres sh -c "cat > /tmp/$1"; }
pgfile place_order.sql <<'EOF'
\set uid random(1, :n_users)
\set p1 random(1, :n_products)
\set p2 random(1, :n_products)
\set p3 random(1, :n_products)
\set key random(1, 1000000000)
BEGIN;
INSERT INTO shop.orders (user_id, total_cents, created_at, status, currency, ship_to)
VALUES (:uid, 3000, now(), 'pending', 'USD', '{"line1":"1 Main St","city":"Springfield","country":"US"}') RETURNING id \gset
INSERT INTO shop.order_items (order_id, product_id, unit_price_cents, line_no, quantity)
VALUES (:id, :p1, 1000, 1, 1), (:id, :p2, 1000, 2, 1), (:id, :p3, 1000, 3, 1);
INSERT INTO shop.order_events (order_id, seq, from_status, to_status) VALUES (:id, 1, NULL, 'pending');
INSERT INTO shop.payments (order_id, amount_cents, currency, method, status, idempotency_key)
VALUES (:id, 3000, 'USD', 'card', 'captured', 'pgbench-' || :id || '-' || :key);
UPDATE shop.orders SET status = 'paid' WHERE id = :id;
INSERT INTO shop.order_events (order_id, seq, from_status, to_status) VALUES (:id, 2, 'pending', 'paid');
COMMIT;
EOF
out=$(pgb -n -c 8 -j 4 -T 30 -D n_users="$(q 'SELECT max(id) FROM users')" -D n_products="$(q 'SELECT max(id) FROM products')" -f /tmp/place_order.sql 2>&1); echo "$out" | tail -n 12
avg=$(echo "$out" | awk '/latency average/ {print $4}')
failed=$(echo "$out" | awk '/number of failed transactions/ {print $5}')
le "A16 W1 average latency ${avg} ms" "$avg" "$(awk -v s="$SCALE" 'BEGIN{print 10*s}')"
eq "A16b W1 failed transactions" "${failed:-0}" 0
summary
```

Notes: `bench.sh` deliberately resets statistics at the start so A13 reflects this benchmark. W1 inserts rows, so run it last and re-run A03, A04 and A07 afterward (they must still pass: the new orders obey the same rules). To make A13 meaningful, run `bash bench.sh` first, then `bash accept.sh`.

### 11.3 What the tests do not prove

List, in your design doc, what no script above checks (for example: concurrent transition races between two sessions, the pre-go-live gap, referential integrity under `ON DELETE` of the future partitioned table, plan stability when statistics change). For each, say whether a test is feasible and what it would look like. This list is graded.

---

## 12. Stretch goals

* S1: Replace the `CHECK`-only state machine with a trigger or a composite-FK trick that enforces `orders.status` equals the latest event (making A07 a guarantee instead of a test). Measure W1 before and after.
* S2: Prove D1 with data: rebuild `orders` with UUIDv4 and UUIDv7 keys and compare load time, index sizes and W1 throughput (Lab 3 method).
* S3: Add a BRIN index on `orders(created_at)`; check `pg_stats.correlation`; compare size and Q11 against the covering B-tree. When does BRIN lose?
* S4: Model sellers (a marketplace order splits per seller, lesson 11.1): write the ERD, DDL and a migration from your schema with a backfill that assigns every existing product to a default seller.
* S5: Build the Lab 10 daily revenue rollup and compare Q11 and Q12 against it; define the staleness you tolerate.
* S6: Row-level security so a seller sees only its lines (Lab 8 method).
* S7: Re-run the whole benchmark at 20M orders (full-path scale of the labs) and plot each budget's headroom; name the first query to fail.
* S8: Write a schema linter in any language that reads the catalogs and reports violated conventions from 6.1 (nullable columns without comment, missing FK indexes, inconsistent column order).

## 13. Deliverables

Submit a directory with:

1. `design.md`: your design document following `templates/design-doc.md`, with all headings kept. How each section applies here:

| Template section | What goes in it for this project |
|---|---|
| 1 Summary | The schema in six sentences, the headline decisions (keys, snapshot prices, event history) and the budget result |
| 2 Requirements | Section 2 of this handout restated with your own priorities and any requirements you added; non-goals from 2.3 |
| 3 Estimation | The tables from section 3 and 6.3 recomputed by you, with the 3x sensitivity note |
| 4 API | The database's interface: the 8 to 10 statements or stored procedures the application will run (place order, transition status, list orders, erase user), with idempotency and retry behavior, isolation level and the error codes the application should handle (`23505` unique violation, `23514` check violation, `23503` foreign-key violation, `40001` serialization failure) |
| 5 Data model | Access patterns (section 8.1), both ERDs, schema decisions table, the index plan with sizes |
| 6 Architecture | One primary PostgreSQL behind a pooler: flow diagrams for place-order and for the customer order list. State what is stateless and what is not |
| 7 Trade-offs considered | D1 to D7 and extras (section 9) |
| 8 Failure analysis | At least: a failed deploy halfway through each migration, a long-running transaction blocking `VALIDATE`, a retried place-order request (idempotency), a hot-user query spike, disk filling during index builds, a bad backfill that wrote wrong data |
| 9 Capacity plan | Measured sizes versus estimates, growth at 3, 6 and 12 months, the first bottleneck and its trigger (for example vacuum, index size versus RAM, WAL volume) |
| 10 Rollout | The migrations of section 10 as phases with entry, exit and abort criteria, and rollback |
| 11 Open questions | At least five real ones (for example: what is the retention policy for payments; who owns erasure of backups) |
| Appendix | Notebook of commands, seeds, raw timings, `EXPLAIN` outputs, the output of `accept.sh` and `bench.sh` |

2. `schema.sql` (everything needed to rebuild from empty), `queries.sql`, `lib.sh`, `accept.sh`, `bench.sh`.
3. `migrations/rc1.sql`, `rc2.sql`, `rc3.sql` with comments marking each step's lock level and rollback.
4. `notebook.md`: date, git SHA, path (A or B), seeds, machine, Postgres settings (`SHOW shared_buffers; SHOW max_wal_size;`), `SCALE`.

## 14. Grading rubric

100 points. Each criterion is scored at one of four levels; the points are the level's fraction of the weight (Exemplary 100 percent, Proficient 75, Developing 40, Insufficient 0).

| Criterion (weight) | Exemplary | Proficient | Developing | Insufficient |
|---|---|---|---|---|
| Requirements and estimation (10) | Every FR/NFR testable and traced to a table, constraint or test; estimates derived with arithmetic, within 25 percent of measured; 3x sensitivity identified correctly | Requirements traced; estimates present, within 50 percent | Requirements restated, estimates are guesses or lack units | Missing or not testable |
| ERDs (10) | Both diagrams render; all keys, cardinalities and optionality correct and justified; snapshots and gaps called out | Minor cardinality or key errors, still consistent with DDL | ERD disagrees with the DDL in places, or no optionality | Missing, or a diagram that does not render |
| Physical schema and constraints (15) | All conventions in 6.1; every rule that can be a constraint is one; the two non-enforceable rules are listed with guarding tests; column-order arithmetic shown | One or two conventions missed; rules mostly enforced | Constraints sparse; rules rely on the application | Tables only, no constraints |
| Index plan (12) | Each index tied to a pattern and a measured use; sizes within 25 percent of arithmetic; rejected indexes explained with evidence | Indexes justified, sizes reported, little evidence for rejects | Indexes present but justification is "it was faster" without plans | Missing, or indexes added without queries |
| Load and data quality (8) | Reproducible with seeds; row counts, skew and orphans checked; timings logged; both paths understood | Load works, partially documented | Load works once, not reproducible | Did not reach 10M orders |
| Benchmarks and analysis (15) | All budgets met or each miss diagnosed from plans with a fix; medians and max reported; W1 explained | Budgets reported; misses noted without root cause | Numbers without plans | No measurements |
| Trade-off review (12) | At least 7 decisions; each with options, criteria tied to IDs, a measured number, the cost of the winner and a revisit trigger | 6 decisions, mostly numbers | 6 decisions of the form "A is better" | Fewer than 6 |
| Migrations (10) | All three rehearsed on 10M rows with durations, lock levels, order justified, rollback and verification per step; RC3 trap handled | Plans complete, two rehearsed | Plans without lock analysis or rehearsal | Missing, or a step that would block writers for minutes unnoticed |
| Design doc and tests (8) | Template headings complete; failure analysis specific; section 11.3 list is honest and useful; scripts pass on a clean rebuild | Complete with generic failure analysis | Several sections thin | Template not followed |

Interpretation: 90 to 100 means you could present this schema to a production review; 75 to 89 is solid with gaps to fix before shipping; 50 to 74 means rework the weak criteria and redo the benchmark; below 50 repeat Labs 1, 2 and 9 first.
